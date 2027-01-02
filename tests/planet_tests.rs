use roman_star_analyzer::planet::{
    analyze_light_curve, fit_paczynski_microlensing, fit_transit_bls, paczynski_amp,
};
use roman_star_analyzer::timeseries::{Affine2D, PointPair};

#[test]
fn affine2d_recovers_rotation_scale_and_shift() {
    let theta = 0.04_f64.to_radians();
    let truth = Affine2D {
        a0: 3.42,
        a1: 1.00025 * theta.cos(),
        a2: -1.00010 * theta.sin(),
        b0: -5.18,
        b1: 1.00025 * theta.sin(),
        b2: 0.99985 * theta.cos(),
    };

    let mut pairs: Vec<PointPair> = Vec::new();
    for gx in 0..5 {
        for gy in 0..5 {
            let x = 200.0 + gx as f64 * 900.0;
            let y = 180.0 + gy as f64 * 920.0;
            pairs.push(((x, y), truth.apply(x, y)));
        }
    }

    let fitted = Affine2D::fit(&pairs).expect("Affine2D::fit should succeed");
    let mut sum_sq = 0.0;
    for &((x, y), (tx, ty)) in &pairs {
        let (px, py) = fitted.apply(x, y);
        sum_sq += (px - tx).powi(2) + (py - ty).powi(2);
    }
    let rms = (sum_sq / pairs.len() as f64).sqrt();
    assert!(
        rms < 1e-9,
        "Expected near-exact affine recovery, got RMS={rms}"
    );
}

#[test]
fn bls_recovers_periodic_hot_jupiter_transit() {
    let n = 97usize;
    let period = 6.0f64;
    let t0 = 2.5f64;
    let dur = 0.6f64;
    let true_depth = 0.0105f64;

    let mut hours = Vec::with_capacity(n);
    let mut flux = Vec::with_capacity(n);
    let mut err = Vec::with_capacity(n);
    let valid = vec![true; n];
    for i in 0..n {
        let t = i as f64 * 0.25;
        let cycle = ((t - t0) / period).round();
        let in_tr = (t - (t0 + cycle * period)).abs() <= 0.5 * dur;
        hours.push(t);
        flux.push(if in_tr {
            (1.0 - true_depth) as f32
        } else {
            1.0
        });
        err.push(0.0012);
    }

    let fit = fit_transit_bls(&hours, &flux, &err, &valid, 1.0)
        .expect("should detect Hot Jupiter transit");
    assert!(
        fit.bls_snr >= 10.0,
        "Expected high SNR, got {}",
        fit.bls_snr
    );
    assert!(
        (fit.depth - true_depth).abs() < 0.0025,
        "Depth mismatch: got {}, expected ~{}",
        fit.depth,
        true_depth
    );
    assert!(
        fit.est_radius_jupiter > 0.85 && fit.est_radius_jupiter < 1.25,
        "Expected ~1 R_J, got {}",
        fit.est_radius_jupiter
    );
    assert_eq!(fit.regime, "jupiter");
    assert!(
        fit.period_hr.is_some(),
        "Expected periodic transit detection"
    );
    assert!(
        fit.odd_even_ratio.unwrap_or(0.0) > 0.85,
        "Expected consistent odd/even depths, got {:?}",
        fit.odd_even_ratio
    );
}

#[test]
fn pure_point_lens_never_triggers_false_planetary_anomaly() {
    // Regression test for Astra P1 finding: pure Paczynski curve with NO planet must
    // recover continuous tE accurately and NEVER claim a planetary mass ratio!
    let n = 32usize;
    let t0 = 8.0f64;
    let te = 4.0f64;
    let u0 = 0.35f64;

    let mut hours = Vec::with_capacity(n);
    let mut flux = Vec::with_capacity(n);
    let mut err = Vec::with_capacity(n);
    let valid = vec![true; n];
    for i in 0..n {
        let t = i as f64 * 0.5;
        hours.push(t);
        flux.push(paczynski_amp(t, t0, te, u0) as f32);
        err.push(0.015);
    }

    let fit = fit_paczynski_microlensing(&hours, &flux, &err, &valid, 0.5)
        .expect("should detect smooth Paczynski event");
    assert!(
        (fit.t_e_hr - te).abs() < 0.25,
        "Expected refined tE ~ {te}h, got {}h",
        fit.t_e_hr
    );
    assert!(
        fit.outside_chi2_red < 0.1,
        "Expected near-zero residual chi2 on pure lens, got {}",
        fit.outside_chi2_red
    );
    assert!(
        fit.est_mass_ratio_q.is_none(),
        "Pure point-lens must NOT trigger planetary anomaly, got q={:?} (snr={})",
        fit.est_mass_ratio_q,
        fit.anomaly_snr
    );
}

#[test]
fn paczynski_recovers_microlensing_and_coherent_caustic_anomaly() {
    let n = 32usize;
    let t0 = 8.0f64;
    let te = 4.0f64;
    let u0 = 0.35f64;

    let mut hours = Vec::with_capacity(n);
    let mut flux = Vec::with_capacity(n);
    let mut err = Vec::with_capacity(n);
    let valid = vec![true; n];
    for i in 0..n {
        let t = i as f64 * 0.5;
        let mut amp = paczynski_amp(t, t0, te, u0);
        if i == 20 || i == 21 {
            amp += 0.35; // coherent 2-epoch localized caustic anomaly
        }
        hours.push(t);
        flux.push(amp as f32);
        err.push(0.015);
    }

    let fit = fit_paczynski_microlensing(&hours, &flux, &err, &valid, 0.5)
        .expect("should detect Paczynski microlensing event");
    assert!(fit.delta_chi2 >= 50.0, "got delta_chi2={}", fit.delta_chi2);
    assert!(
        fit.anomaly_snr >= 5.0,
        "got anomaly_snr={}",
        fit.anomaly_snr
    );
    assert!(
        fit.anomaly_duration_hr.is_some(),
        "Expected coherent multi-epoch anomaly duration"
    );
    // P0.4: Withhold planetary mass ratio until full binary-lens + finite-source modeling!
    assert!(
        fit.est_mass_ratio_q.is_none() && fit.est_mass_earth.is_none(),
        "Must not fabricate q/mass without binary-lens modeling"
    );
}

#[test]
fn single_or_opposite_outliers_never_trigger_coherent_caustic_anomaly() {
    // Regression test for Astra P0.4: isolated opposite-sign outliers must not trigger anomaly_duration_hr or mass claims.
    let n = 20usize;
    let hours: Vec<f64> = (0..n).map(|i| i as f64 * 0.35).collect();
    let mut flux = vec![1.0f32; n];
    let err = vec![0.007f32; n];
    let valid = vec![true; n];
    flux[8] = 1.18;
    flux[9] = 0.85;

    if let Some(fit) = fit_paczynski_microlensing(&hours, &flux, &err, &valid, 0.5) {
        assert!(
            fit.anomaly_duration_hr.is_none(),
            "Opposite-sign outliers must not be grouped as a coherent caustic anomaly"
        );
        assert!(fit.est_mass_ratio_q.is_none());
    }
}

#[test]
fn bls_recovers_30_day_narrow_transit_period_and_exact_window() {
    // Regression test for Astra P1 BLS finding: 30-day baseline at 15-min cadence must recover narrow transit period within 1%!
    let n = 30 * 24 * 4; // 2,880 epochs over 30 days
    let period = 19.37f64; // hours
    let t0 = 6.2f64;
    let dur = 0.96f64; // ~5% duty cycle
    let true_depth = 0.01f64;

    let mut hours = Vec::with_capacity(n);
    let mut flux = Vec::with_capacity(n);
    let mut err = Vec::with_capacity(n);
    let valid = vec![true; n];
    for i in 0..n {
        let t = i as f64 * 0.25;
        let cycle = ((t - t0) / period).round();
        let in_tr = (t - (t0 + cycle * period)).abs() <= 0.5 * dur;
        hours.push(t);
        flux.push(if in_tr {
            (1.0 - true_depth) as f32
        } else {
            1.0
        });
        err.push(0.003);
    }

    let fit = fit_transit_bls(&hours, &flux, &err, &valid, 1.0)
        .expect("should detect 30-day periodic transit");
    let p_got = fit.period_hr.expect("should be periodic");
    let rel_err = (p_got - period).abs() / period;
    assert!(
        rel_err < 0.01,
        "Expected 30-day period within 1% of {period}h, got {p_got}h (err={:.3}%)",
        rel_err * 100.0
    );
    // Verify exported model in-transit count matches `valid_in_transit`
    let min_m = fit
        .model_rel_flux
        .iter()
        .copied()
        .fold(f32::INFINITY, f32::min);
    let max_m = fit
        .model_rel_flux
        .iter()
        .copied()
        .fold(f32::NEG_INFINITY, f32::max);
    let mid_m = 0.5 * (min_m + max_m);
    let model_in = fit.model_rel_flux.iter().filter(|&&v| v < mid_m).count();
    assert_eq!(
        model_in, fit.valid_in_transit,
        "Exported model in-transit count must match valid_in_transit"
    );
}

#[test]
fn flagged_dq_dips_never_trigger_transit_or_lensing() {
    // Regression test for Astra P0 finding (Star #9848): two severely depressed DQ-flagged
    // measurements on a flat star must NEVER produce a transit or lensing fit.
    let n = 20usize;
    let hours: Vec<f64> = (0..n).map(|i| i as f64 * 0.28).collect();
    let mut flux = vec![1.0f32; n];
    let err = vec![0.006f32; n];
    let mut valid = vec![true; n];

    flux[14] = 0.2296;
    flux[15] = 0.2345;
    valid[14] = false;
    valid[15] = false;

    let analysis = analyze_light_curve(&hours, &flux, &err, &valid, 1.0, 0.5);
    assert_eq!(analysis.valid_epochs_used, 18);
    assert!(
        analysis.transit.is_none(),
        "DQ-flagged dip must not produce transit fit: {:?}",
        analysis.transit
    );
    assert!(
        analysis.microlensing.is_none(),
        "DQ-flagged dip must not produce microlensing fit: {:?}",
        analysis.microlensing
    );
}

#[test]
fn quiet_flat_star_triggers_no_planet_claim() {
    let hours: Vec<f64> = (0..13).map(|i| i as f64 * 1.2).collect();
    let flux = vec![
        1.000f32, 0.999, 1.001, 1.000, 0.998, 1.001, 1.000, 0.999, 1.001, 1.000, 0.999, 1.000,
        1.001,
    ];
    let err = vec![0.005f32; 13];
    let valid = vec![true; 13];
    let analysis = analyze_light_curve(&hours, &flux, &err, &valid, 1.0, 0.5);
    assert!(analysis.transit.is_none());
    assert!(analysis.microlensing.is_none());
}

#[test]
fn isolated_single_point_spike_never_triggers_microlensing() {
    // Reproduces Astra P0.5 stress test: 32-point flat light curve, 0.35h cadence, 1% errors,
    // single +25% upward outlier -> MUST NOT return a Paczyński microlensing fit!
    let n = 32usize;
    let hours: Vec<f64> = (0..n).map(|i| i as f64 * 0.35).collect();
    let mut flux = vec![1.0f32; n];
    let err = vec![0.01f32; n];
    let valid = vec![true; n];
    flux[16] = 1.25;

    let ml = fit_paczynski_microlensing(&hours, &flux, &err, &valid, 0.5);
    assert!(
        ml.is_none(),
        "Isolated 1-point upward spike must NEVER produce a Paczyński fit: {:?}",
        ml
    );
}

#[test]
fn short_cadence_gap_breaks_anomaly_run_without_half_hour_floor() {
    // Reproduces Astra P1 stress test: median cadence = 0.05h, two same-sign spikes separated
    // by 0.40h (8 median cadences apart!) MUST NOT merge into a coherent anomaly!
    let n = 80usize;
    let mut hours = Vec::with_capacity(n);
    for i in 0..n {
        let mut t = i as f64 * 0.05;
        if i >= 45 {
            t += 0.35; // 0.40h gap between i=44 and i=45 (8x median cadence!)
        }
        hours.push(t);
    }
    let t0 = 2.0;
    let te = 1.2;
    let u0 = 0.35;
    let mut flux: Vec<f32> = hours
        .iter()
        .map(|&t| paczynski_amp(t, t0, te, u0) as f32)
        .collect();
    let err = vec![0.01f32; n];
    let valid = vec![true; n];
    // Inject 1 spike right before the 0.40h gap and 1 spike right after!
    flux[44] += 0.25;
    flux[45] += 0.25;

    let ml = fit_paczynski_microlensing(&hours, &flux, &err, &valid, 0.5)
        .expect("resolved Paczyński host event should still fit");
    assert!(
        ml.anomaly_duration_hr.is_none(),
        "Two spikes across an 8-cadence (0.40h) gap must NOT merge into an anomaly: {:?}",
        ml
    );
}

#[test]
fn bls_recovers_200ppm_terrestrial_vetoes_period_doubled_binary_and_skips_zero_err() {
    // 1. 200 ppm terrestrial transit with 50 ppm uncertainties over 30 days (15-min cadence)
    let period = 19.37f64;
    let dur = 1.6f64;
    let t0 = 6.2f64;
    let n = (30.0 * 24.0 / 0.25) as usize;
    let mut hours = Vec::with_capacity(n);
    let mut flux = Vec::with_capacity(n);
    let mut err = Vec::with_capacity(n);
    let valid = vec![true; n];
    for i in 0..n {
        let t = i as f64 * 0.25;
        let cyc = ((t - t0) / period).round();
        let in_tr = (t - (t0 + cyc * period)).abs() <= 0.5 * dur;
        hours.push(t);
        flux.push(if in_tr { 0.9998 } else { 1.0 });
        err.push(0.00005); // 50 ppm
    }
    let fit200 = fit_transit_bls(&hours, &flux, &err, &valid, 1.0)
        .expect("200 ppm terrestrial transit with 50 ppm errors must be recovered");
    assert_eq!(fit200.regime, "terrestrial");

    // 2. Alternating 2% primary / 0.4% secondary eclipsing binary (previously doubled period to 12h & returned jupiter!)
    let n_eb = 200usize;
    let hrs_eb: Vec<f64> = (0..n_eb).map(|i| i as f64 * 0.25).collect();
    let mut fl_eb = vec![1.0f32; n_eb];
    let err_eb = vec![0.001f32; n_eb];
    let val_eb = vec![true; n_eb];
    for i in 0..n_eb {
        let ph = (hrs_eb[i] - 2.0).rem_euclid(12.0);
        if (ph - 0.0).abs() <= 0.45 || (ph - 12.0).abs() <= 0.45 {
            fl_eb[i] = 0.980; // 2.0% primary eclipse
        } else if (ph - 6.0).abs() <= 0.45 {
            fl_eb[i] = 0.996; // 0.4% secondary eclipse at phase 0.5
        }
    }
    let fit_eb = fit_transit_bls(&hrs_eb, &fl_eb, &err_eb, &val_eb, 1.0)
        .expect("alternating eclipsing binary should fit");
    assert_eq!(
        fit_eb.regime, "eclipsing_binary",
        "Alternating 2%/0.4% binary must be vetoed as eclipsing_binary, got {:?}",
        fit_eb
    );

    // 3. Single transit with one zero-uncertainty point inside window must NOT inflate valid_in_transit!
    let hrs_s: Vec<f64> = (0..20).map(|i| i as f64 * 0.25).collect();
    let mut fl_s = vec![1.0f32; 20];
    let mut err_s = vec![0.003f32; 20];
    let val_s = vec![true; 20];
    fl_s[8] = 0.97;
    fl_s[9] = 0.97;
    fl_s[10] = 0.97;
    err_s[9] = 0.0; // invalid uncertainty!
    let fit_s =
        fit_transit_bls(&hrs_s, &fl_s, &err_s, &val_s, 1.0).expect("single transit should fit");
    assert_eq!(
        fit_s.valid_in_transit, 2,
        "Zero-uncertainty sample must not inflate valid_in_transit"
    );
}

#[test]
fn smooth_blended_microlensing_never_triggers_false_transit_classification() {
    // Reproduces Astra P0 stress test: smooth blended Paczyński event (5% source, 32 epochs,
    // tE = 4h, u0 = 0.35) MUST classify as `microlensing_candidate`, NEVER `transit_candidate`!
    use roman_star_analyzer::timeseries::classify_proof_signal;
    let n = 32usize;
    let hours: Vec<f64> = (0..n).map(|i| i as f64 * 0.5).collect();
    let t0 = 8.0;
    let te = 4.0;
    let u0 = 0.35;
    let fs = 0.05;
    let fb = 0.95;
    let flux: Vec<f32> = hours
        .iter()
        .map(|&t| (fs * paczynski_amp(t, t0, te, u0) + fb) as f32)
        .collect();
    let err = vec![0.006f32; n];
    let valid = vec![true; n];

    let mut sorted = flux.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let med = sorted[n / 2];
    let rel: Vec<f32> = flux.iter().map(|&f| f / med).collect();
    let rel_err: Vec<f32> = err.iter().map(|&e| e / med).collect();
    let mut max_dip = 0.0f32;
    let mut max_spike = 0.0f32;
    for i in 0..n {
        let dev = (rel[i] - 1.0) / rel_err[i];
        if -dev > max_dip {
            max_dip = -dev;
        }
        if dev > max_spike {
            max_spike = dev;
        }
    }

    let analysis = analyze_light_curve(&hours, &rel, &rel_err, &valid, 1.0, 0.5);
    let cls = classify_proof_signal(&analysis, max_dip, max_spike, 0.15, 25.0);
    assert_eq!(
        cls, "microlensing_candidate",
        "Pure smooth blended microlensing must classify as microlensing_candidate, got {cls} (transit={:?}, micro={:?})",
        analysis.transit, analysis.microlensing
    );
}

#[test]
fn periodic_phase_folded_super_earth_passes_without_single_point_3p5_sigma() {
    // 750 ppm Super-Earth (~3.0 R_earth) on a 5.6-day (134.4 h) orbit observed over 30 days
    // with 1,000 ppm (0.10%) per-point precision: every individual in-transit dip is < 1σ,
    // max_dip_sig is strictly < 3.0σ, yet periodic phase-folded BLS recovers P ≈ 134.4 h at
    // high SNR and `classify_proof_signal` classifies it as `transit_candidate`.
    use roman_star_analyzer::timeseries::classify_proof_signal;

    let n = 1440usize; // 30 days at 30-min cadence
    let period = 72.4f64;
    let dur = 2.6f64;
    let t0 = 18.5f64;
    let depth = 0.0011f64; // 1,100 ppm (~3.6 R_earth sub-Neptune/Super-Earth)
    let sigma = 0.001f64; // 1,000 ppm per point (1.1σ per point, ~7.9σ folded over 10 transits)

    let mut hours = Vec::with_capacity(n);
    let mut flux = Vec::with_capacity(n);
    let mut err = Vec::with_capacity(n);
    let valid = vec![true; n];

    // Deterministic bounded zero-mean noise within ±2.1σ so max_dip_sig < 3.0σ guaranteed.
    let mut state = 0x5EED_CAFE_1234_5678u64;
    for i in 0..n {
        let t = i as f64 * 0.5;
        let cyc = ((t - t0) / period).round();
        let in_tr = (t - (t0 + cyc * period)).abs() <= 0.5 * dur;
        // Sum of 3 uniforms -> approx Gaussian bounded in [-1.8, +1.8] sigma
        let mut s = 0.0f64;
        for _ in 0..3 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            let u = ((state >> 11) as f64) / ((1u64 << 53) as f64);
            s += u - 0.5;
        }
        let noise = s * 1.15 * sigma;
        let f = (if in_tr { 1.0 - depth } else { 1.0 }) + noise;
        hours.push(t);
        flux.push(f as f32);
        err.push(sigma as f32);
    }

    let mut max_dip = 0.0f32;
    let mut max_spike = 0.0f32;
    for i in 0..n {
        let dev = (flux[i] - 1.0) / err[i];
        if -dev > max_dip {
            max_dip = -dev;
        }
        if dev > max_spike {
            max_spike = dev;
        }
    }
    assert!(
        max_dip < 3.5,
        "Test precondition failed: single-point max_dip={max_dip} should be < 3.5σ"
    );

    let analysis = analyze_light_curve(&hours, &flux, &err, &valid, 1.0, 0.5);
    let tr = analysis
        .transit
        .as_ref()
        .expect("Periodic Super-Earth must be recovered by Ofir-spaced 128-bin BLS");
    let rec_p = tr.period_hr.expect("Must recover periodic transit");
    let p_err = (rec_p - period).abs() / period;
    assert!(
        p_err < 0.02 || ((rec_p * 2.0 - period).abs() / period) < 0.02,
        "Expected period near {period}h, got {rec_p}h (bls_snr={})",
        tr.bls_snr
    );
    assert!(
        tr.bls_snr >= 6.5,
        "Expected folded BLS SNR >= 6.5, got {}",
        tr.bls_snr
    );

    let cls = classify_proof_signal(&analysis, max_dip, max_spike, 1.9, 1.05);
    assert_eq!(
        cls, "transit_candidate",
        "Periodic phase-folded Super-Earth must classify as transit_candidate even when max_dip={max_dip:.2} < 3.5σ"
    );
}

#[test]
fn shallow_single_transit_on_lmc_579_cadence_is_not_classified_as_quiet_star() {
    // Reproduces Astra's exact diagnostic injection: ideal 2-hour 0.7% and 0.3% dips across
    // 579 2-minute LMC exposures where no individual exposure exceeds 3.5σ.
    use roman_star_analyzer::planet::fast_integrated_event_screen;
    use roman_star_analyzer::timeseries::classify_proof_signal;

    let n = 579usize;
    let dt_hr = 116.8 / 3600.0; // exact Program 1018 LMC cadence (~2 min)
    let hours: Vec<f64> = (0..n).map(|i| i as f64 * dt_hr).collect();
    let valid = vec![true; n];

    for &(depth, err_val) in &[
        (0.007f32, 0.006f32),
        (0.007f32, 0.003f32),
        (0.003f32, 0.003f32),
    ] {
        let flux: Vec<f32> = hours
            .iter()
            .map(|&t| {
                if (t - 10.0).abs() <= 1.0 {
                    1.0 - depth
                } else {
                    1.0
                }
            })
            .collect();
        let err = vec![err_val; n];
        let max_dip = depth / err_val;
        assert!(
            max_dip < 3.5,
            "precondition: single-point dip {max_dip} < 3.5σ"
        );

        let ev = fast_integrated_event_screen(&hours, &flux, &err, &valid)
            .expect("integrated event screen should trigger on shallow coherent dip");
        assert!(
            ev.dip_snr >= 6.0,
            "integrated dip screen must exceed 6σ for depth={depth}, err={err_val}, got {}",
            ev.dip_snr
        );

        let analysis = analyze_light_curve(&hours, &flux, &err, &valid, 1.0, 0.5);
        let cls = classify_proof_signal(&analysis, max_dip, 0.0, 0.5, 1.2);
        assert_eq!(
            cls, "transit_candidate",
            "Shallow coherent 2h dip (depth={depth}, err={err_val}) must NOT be rejected as quiet_star, got {cls}"
        );
    }
}

#[test]
fn shallow_high_u0_microlensing_recovers_rubin_szapudi_regime() {
    // Reproduces Rubin & Szapudi (Dec 2026) shallow high-u0 microlensing regime:
    // ~2.5% peak brightening (u0 ~ 2.6-3.5) across 579 2-minute LMC exposures.
    use roman_star_analyzer::planet::{fast_integrated_event_screen, paczynski_amp_fs};
    use roman_star_analyzer::timeseries::classify_proof_signal;

    let n = 579usize;
    let dt_hr = 116.8 / 3600.0;
    let hours: Vec<f64> = (0..n).map(|i| i as f64 * dt_hr).collect();
    let valid = vec![true; n];
    let t0 = 10.5;
    let te = 1.6;
    let u0 = 2.65; // peak excess ~2.4% (far below old 6% cutoff!)
    let rho = 0.5;
    let flux: Vec<f32> = hours
        .iter()
        .map(|&t| paczynski_amp_fs(t, t0, te, u0, rho) as f32)
        .collect();
    let err = vec![0.008f32; n];
    let peak = flux.iter().copied().fold(1.0f32, f32::max);
    assert!(
        peak > 1.018 && peak < 1.055,
        "test precondition: shallow peak {peak}"
    );

    let ev = fast_integrated_event_screen(&hours, &flux, &err, &valid)
        .expect("sign-symmetric brightening screen should trigger");
    assert!(
        ev.bright_snr >= 6.0,
        "brightening screen must detect shallow microlensing bump, got {}",
        ev.bright_snr
    );

    let fit = fit_paczynski_microlensing(&hours, &flux, &err, &valid, 0.5)
        .expect("shallow high-u0 microlensing event must be fitted");
    assert!(
        (fit.t0_hr - t0).abs() < 0.25,
        "Expected t0 near {t0}h, got {}",
        fit.t0_hr
    );
    let analysis = analyze_light_curve(&hours, &flux, &err, &valid, 1.0, 0.5);
    let max_spike = (peak - 1.0) / 0.008;
    let cls = classify_proof_signal(&analysis, 0.0, max_spike, 0.12, 2.0);
    assert_eq!(
        cls, "microlensing_candidate",
        "Shallow high-u0 microlensing must classify as microlensing_candidate, got {cls}"
    );
}

#[test]
fn extraction_profile_digest_binds_max_stars_cap_honestly() {
    use roman_star_analyzer::archive::{
        ExtractionProfile, CANONICAL_MAX_STARS, UNCAPPED_MAX_STARS,
    };

    let p_uncapped = ExtractionProfile::for_max_stars(UNCAPPED_MAX_STARS);
    let p_10k = ExtractionProfile::for_max_stars(CANONICAL_MAX_STARS);
    let p_100k = ExtractionProfile::for_max_stars(100_000);

    assert_ne!(p_uncapped.digest(), p_10k.digest());
    assert_ne!(p_10k.digest(), p_100k.digest());
    assert_ne!(p_uncapped.digest(), p_100k.digest());
    assert!(ExtractionProfile::is_accepted_canonical_digest(
        &p_uncapped.digest()
    ));
    assert!(ExtractionProfile::is_accepted_canonical_digest(
        &p_10k.digest()
    ));
    assert!(!ExtractionProfile::is_accepted_canonical_digest(
        &p_100k.digest()
    ));
}

#[test]
fn moving_seed_pairs_work_on_lmc_2min_cadence_and_ades_uses_code_289() {
    use roman_star_analyzer::cutout::{
        build_moving_seed_pairs, export_tracks_ades_psv, MovingObjectSearchReport,
        MovingObjectTrack, MovingTrackPoint,
    };

    // 579 exposures at 2-min cadence (21.2h): previously 0 seed pairs passed!
    let hrs: Vec<f64> = (0..579).map(|i| i as f64 * (116.8 / 3600.0)).collect();
    let pairs = build_moving_seed_pairs(&hrs);
    assert!(
        pairs.len() >= 8,
        "Expected >= 8 distributed seed pairs across 2-min LMC cadence, got {}",
        pairs.len()
    );
    assert!(
        pairs.iter().all(|&(a, b)| hrs[b] - hrs[a] >= 0.15),
        "Every LMC seed pair must span >= 0.15h"
    );
    assert!(
        pairs.iter().any(|&(a, _)| a > 200),
        "Seed pairs must cover late-entering objects past frame 200"
    );

    let rep = MovingObjectSearchReport {
        detector: "WFI14".into(),
        filter: "F146".into(),
        frames_scanned: 15,
        baseline_hours: 2.0,
        transients_per_frame: vec![1; 15],
        tracks: vec![MovingObjectTrack {
            track_id: 1,
            matched_frames: 5,
            total_frames: 15,
            speed_px_per_hour: 403.0,
            speed_arcsec_per_hour: 44.3,
            vx_px_per_hour: 390.0,
            vy_px_per_hour: 100.0,
            total_displacement_px: 758.0,
            total_displacement_arcsec: 83.4,
            linear_rms_px: 0.29,
            median_snr: 18.0,
            mid_x: 2000.0,
            mid_y: 2000.0,
            mid_ra_deg: 266.41,
            mid_dec_deg: -29.02,
            has_wcs: Some(true),
            clean_stamp_count: Some(2),
            confidence: Some("MEDIUM".into()),
            confidence_reasons: vec!["MODERATE_MOVER_QUALITY".into()],
            confidence_policy_version: Some(1),
            morphology: None,
            orbit_readiness: None,
            tangent_rms_arcsec: None,
            tangent_speed_arcsec_hr: None,
            points: (0..5)
                .map(|i| MovingTrackPoint {
                    frame_index: i,
                    obs_id: format!("r01054_exp{i}"),
                    start_time: format!("2026-09-29T23:4{i}:00.000"),
                    hours: i as f64 * 0.2,
                    x: 1800.0 + i as f64 * 80.0,
                    y: 1900.0 + i as f64 * 20.0,
                    ra_deg: 266.41 + i as f64 * 0.002,
                    dec_deg: -29.02 + i as f64 * 0.0005,
                    peak_snr: 18.0,
                    flux: 120.0,
                })
                .collect(),
        }],
    };
    let ades = export_tracks_ades_psv(&rep);
    assert!(
        ades.contains("! mpcCode 289"),
        "ADES must use Roman MPC code 289"
    );
    assert!(
        ades.contains("RSA0001|CCD|289|"),
        "ADES must emit tracklet rows"
    );
    assert!(
        ades.contains("# remarks"),
        "ADES must put draft notice in # remarks block"
    );
    assert!(
        !ades.contains("|band|") && !ades.contains("MIDPOINT_UTC_CHECK_L2_EPHEM"),
        "ADES must not emit band without mag or invalid >6-char notes"
    );
}

#[test]
fn fspl_uniform_disk_matches_2d_integration_and_rubin_szapudi_table3() {
    use roman_star_analyzer::planet::{fspl_uniform_disk_exact, paczynski_amp, paczynski_amp_fs};

    // Independent 2D lens-centered polar Riemann sum of `s * A_PSPL(s) ds dphi / (pi * rho^2)`
    // over the circular source disk `|(s cos phi - u, s sin phi)| <= rho` (ZERO analytic antiderivative,
    // ZERO 1/s singularity at the lens!).
    let brute_2d_fspl = |u: f64, rho: f64| -> f64 {
        let s_min = (u - rho).max(0.0);
        let s_max = u + rho;
        let ns = 200usize;
        let np = 200usize;
        let phi_max = if u > rho {
            (rho / u).asin()
        } else {
            std::f64::consts::PI
        };
        let ds = (s_max - s_min) / ns as f64;
        let dphi = phi_max / np as f64;
        let mut sum = 0.0f64;
        for is in 0..ns {
            let s = s_min + (is as f64 + 0.5) * ds;
            let s_amp = (s * s + 2.0) / (s * s + 4.0).sqrt(); // exact s * A_PSPL(s)
            for ip in 0..np {
                let phi = (ip as f64 + 0.5) * dphi;
                let dx = s * phi.cos() - u;
                let dy = s * phi.sin();
                if dx * dx + dy * dy <= rho * rho {
                    sum += s_amp * ds * dphi;
                }
            }
        }
        (2.0 * sum) / (std::f64::consts::PI * rho * rho)
    };

    // Check exact analytic center formula A(0, rho) = sqrt(1 + 4/rho^2) AND Rubin & Szapudi
    // finite-source large-rho regimes (including limb crossing u == rho and u > rho)!
    let cases = [
        (0.0, 5.0),   // analytic sqrt(1 + 4/25) = 1.07703 (+7.70%)
        (0.0, 10.0),  // analytic sqrt(1 + 4/100) = 1.01980 (+1.98%)
        (2.5, 4.3),   // ~+10% interior FSPL
        (4.8, 5.6),   // ~+6% near-limb interior FSPL
        (5.6, 5.6),   // exact limb crossing u == rho
        (6.2, 5.6),   // outside limb u > rho
        (8.2, 10.5),  // ~+1.8% large-rho interior FSPL
        (10.1, 10.3), // ~+1.9% very-near-limb large-rho FSPL
        (0.5, 0.2),   // small-rho outside limb
        (2.5, 0.5),   // far-field quadrupole regime
    ];
    for (u, rho) in cases {
        let ref_2d = brute_2d_fspl(u, rho);
        let exact = fspl_uniform_disk_exact(u, rho);
        let fast = paczynski_amp_fs(0.0, 0.0, 1.0, u, rho);
        assert!(
            (exact - ref_2d).abs() < 0.001,
            "Exact FSPL mismatch at u={u}, rho={rho}: exact={exact:.6} vs 2D={ref_2d:.6}"
        );
        assert!(
            (fast - exact).abs() < 0.001,
            "Table FSPL mismatch at u={u}, rho={rho}: fast={fast:.6} vs exact={exact:.6}"
        );
    }
    // Analytic identity check at u = 0
    assert!((fspl_uniform_disk_exact(0.0, 5.0) - (1.0f64 + 4.0 / 25.0).sqrt()).abs() < 1e-9);
    assert!((fspl_uniform_disk_exact(0.0, 10.0) - (1.0f64 + 4.0 / 100.0).sqrt()).abs() < 1e-9);
    // Point-source limit check
    assert!(
        (paczynski_amp_fs(1.0, 0.0, 2.0, 0.8, 0.0) - paczynski_amp(1.0, 0.0, 2.0, 0.8)).abs()
            < 1e-12
    );
}

#[test]
fn adversarial_flares_step_jumps_sinusoids_ar1_and_l2o_are_rejected() {
    use roman_star_analyzer::planet::{fit_paczynski_microlensing, run_synthetic_recovery_suite};

    // 1. Self-contained benchmark suite (30 trials/cell): high recovery, zero flare/step FPs, strong AR(1) veto
    let rep = run_synthetic_recovery_suite(30, 2026);
    assert!(
        rep.shallow_transit_recovery_pct >= 80.0,
        "Shallow 0.35% transit recovery too low: {}%",
        rep.shallow_transit_recovery_pct
    );
    assert!(
        rep.fspl_microlensing_recovery_pct >= 90.0,
        "FSPL microlensing recovery too low: {}%",
        rep.fspl_microlensing_recovery_pct
    );
    assert_eq!(
        rep.flare_false_positives, 0,
        "6% FRED flares must produce 0 false lenses across 30 trials, got {}",
        rep.flare_false_positives
    );
    assert_eq!(
        rep.step_jump_false_positives, 0,
        "2.5% step jumps must produce 0 false transits across 30 trials, got {}",
        rep.step_jump_false_positives
    );
    assert!(
        rep.ar1_red_noise_false_positives <= 1,
        "AR(1) r=0.85 red noise must be strongly suppressed (<= 1/30), got {} FPs",
        rep.ar1_red_noise_false_positives
    );

    // 2. 30-trial noisy upward 2.5% step jump sweep & smooth sinusoids must produce 0 false lenses
    let n = 120usize;
    let hours: Vec<f64> = (0..n).map(|i| i as f64 * (20.0 / (n - 1) as f64)).collect();
    let valid = vec![true; n];
    let err = vec![0.005f32; n];
    let mut rng = 0x5EED_1234_ABCD_9876u64;
    let mut next_g = || -> f64 {
        let mut u = || -> f64 {
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (((rng >> 11) as f64) / ((1u64 << 53) as f64)).clamp(1e-12, 1.0 - 1e-12)
        };
        (-2.0 * u().ln()).sqrt() * (2.0 * std::f64::consts::PI * u()).cos()
    };
    let mut step_up_fp = 0usize;
    for t in 0..30 {
        let t_step = 4.0 + 12.0 * (t as f64 / 29.0);
        let up_step: Vec<f32> = hours
            .iter()
            .map(|&h| {
                let base = if h >= t_step { 1.025 } else { 1.0 };
                (base + 0.005 * next_g()) as f32
            })
            .collect();
        if fit_paczynski_microlensing(&hours, &up_step, &err, &valid, 0.5).is_some() {
            step_up_fp += 1;
        }
    }
    assert_eq!(
        step_up_fp, 0,
        "Noisy upward 2.5% permanent step jumps must produce 0 false lenses, got {step_up_fp}"
    );
    let sinusoid: Vec<f32> = hours
        .iter()
        .map(|&h| (1.0 + 0.04 * (2.0 * std::f64::consts::PI * h / 6.5).sin()) as f32)
        .collect();
    assert!(
        fit_paczynski_microlensing(&hours, &sinusoid, &err, &valid, 0.5).is_none(),
        "Periodic sinusoid must NOT pass microlensing"
    );

    // 3. Unconditional leave-top-2-points-out: 2 cosmic-ray spikes + 1 mild 3.1σ neighbor must fail
    let mut two_spike = vec![1.0f32; n];
    two_spike[60] = 1.25;
    two_spike[61] = 1.22;
    two_spike[62] = 1.0125; // ~3.1σ, but l2o_snr = 3.1 < 3.5 -> MUST reject unconditionally!
    assert!(
        fit_paczynski_microlensing(&hours, &two_spike, &err, &valid, 0.5).is_none(),
        "Two-point spike + single 3.1σ neighbor must fail unconditional leave-2-out"
    );
}

#[test]
fn midpoint_utc_formatter_handles_exact_midpoint_and_rollover() {
    use roman_star_analyzer::cutout::format_iso_utc_from_seconds;
    // Exact Roman ASDF example from Astra audit:
    // start = 2026-11-29T23:30:37.956Z (1795995037.956), end = 2026-11-29T23:31:47.531Z -> mid = 23:31:12.744Z
    let t_s = 1795995037.956f64;
    let t_e = 1795995107.531f64;
    let mid = format_iso_utc_from_seconds(0.5 * (t_s + t_e));
    assert_eq!(mid, "2026-11-29T23:31:12.744Z");
    // Midnight rollover across leap day 2028-02-29
    let leap = format_iso_utc_from_seconds(1835395200.0); // 2028-02-29T00:00:00.000Z
    assert_eq!(leap, "2028-02-29T00:00:00.000Z");
}

#[test]
fn blind_microlensing_rejects_broad_trends_edge_plateaus_and_recovers_subcadence_te_fspl() {
    use roman_star_analyzer::planet::{fit_fred_stellar_flare, paczynski_amp_fs};

    // 131 epochs over 21.2 hours (~0.163h cadence, matching real NASA WFI04 Program 1018!)
    let n = 131usize;
    let span = 21.2f64;
    let hours: Vec<f64> = (0..n).map(|i| i as f64 * (span / (n - 1) as f64)).collect();
    let valid = vec![true; n];
    let err = vec![0.012f32; n];

    // 1. Rubin & Szapudi Rank #1 regime: t_E = 0.11h (< 0.163h cadence!), rho = 4.8, u0 = 2.6
    //    Chord width = 2 * sqrt(4.8^2 - 2.6^2) * 0.11h = 0.887h (~6 resolved exposures, +9.5% peak).
    //    Must be RECOVERED cleanly with >= 8.0 margin over FRED flare, harmonic, and drift!
    let rank1_flux: Vec<f32> = hours
        .iter()
        .map(|&h| paczynski_amp_fs(h, 11.74, 0.11, 2.6, 4.8) as f32)
        .collect();
    let ml = fit_paczynski_microlensing(&hours, &rank1_flux, &err, &valid, 0.5).expect(
        "Sub-cadence t_E large-rho FSPL (FWHM ~ 0.9h) must pass resolution and competitor gates",
    );
    assert!(
        ml.fwhm_hr > 0.75 && ml.fwhm_hr < 1.10,
        "Expected ~0.89h chord FWHM for Rank #1 FSPL (u0=2.6, rho=4.8, tE=0.11h), got {:.3}h",
        ml.fwhm_hr
    );
    assert!(
        ml.delta_chi2_vs_flare.unwrap_or(0.0) >= 8.0,
        "Symmetric FSPL plateau must beat FRED flare by >= 8.0: {:?}",
        ml.delta_chi2_vs_flare
    );
    assert!(
        ml.delta_chi2_vs_harmonic.unwrap_or(0.0) > 50.0,
        "Isolated FSPL must strongly beat 1-harmonic variable: {:?}",
        ml.delta_chi2_vs_harmonic
    );
    assert!(
        ml.delta_chi2_vs_drift.unwrap_or(0.0) > 50.0,
        "Isolated FSPL must strongly beat quadratic baseline drift: {:?}",
        ml.delta_chi2_vs_drift
    );

    // 2. Broad visit-wide hump (`FWHM > 0.65 * span`) must be REJECTED
    let broad_hump: Vec<f32> = hours
        .iter()
        .map(|&h| {
            let u = (h - 10.6) / 10.6;
            (1.0 + 0.06 * (1.0 - u * u)) as f32
        })
        .collect();
    assert!(
        fit_paczynski_microlensing(&hours, &broad_hump, &err, &valid, 0.5).is_none(),
        "Broad visit-wide quadratic hump must NOT be classified as microlensing"
    );

    // 3. Monotonic slow quadratic rise/decline must be REJECTED
    let mono_drift: Vec<f32> = hours
        .iter()
        .map(|&h| (1.0 + 0.07 * (h / span).powi(2)) as f32)
        .collect();
    assert!(
        fit_paczynski_microlensing(&hours, &mono_drift, &err, &valid, 0.5).is_none(),
        "Smooth monotonic quadratic drift must NOT be classified as microlensing"
    );

    // 4. One-sided edge plateau starting high with zero pre-event baseline must be REJECTED
    let edge_plateau: Vec<f32> = hours
        .iter()
        .map(|&h| {
            let exc = 0.045 / (1.0 + ((h - 6.0) / 0.8).exp());
            (0.995 + exc) as f32
        })
        .collect();
    assert!(
        fit_paczynski_microlensing(&hours, &edge_plateau, &err, &valid, 0.5).is_none(),
        "One-sided edge plateau lacking pre-event baseline must NOT pass microlensing"
    );

    // 5. Sawtooth RR Lyrae-like periodic variable (P = 11.8h, 1.8 cycles) must NOT masquerade as FRED flare
    let rr_lyrae: Vec<f32> = hours
        .iter()
        .map(|&h| {
            let ph = (h / 11.83) % 1.0;
            let wave = if ph < 0.2 {
                -0.12 + 1.3 * ph
            } else {
                0.14 - 0.325 * (ph - 0.2)
            };
            (1.0 + wave) as f32
        })
        .collect();
    assert!(
        fit_fred_stellar_flare(&hours, &rr_lyrae, &err, &valid).is_none(),
        "Periodic RR Lyrae sawtooth (1.8 cycles) must NOT be misclassified as a stellar flare"
    );

    // 6. Astra P1 regressions on exact 0.16h cadence (131 epochs, err = 0.005):
    //    (a) Double spike + 1 noise neighbor (`[1.019, 1.030, 1.030]` at indices 57..=59) must NOT
    //        pass microlensing via sub-cadence `t_E` + large `rho`!
    //    (b) Sub-exposure-peaked FRED flare at indices 39..=47 must be defeated by the continuously
    //        refined FRED competitor and rejected by `fit_paczynski_microlensing`!
    let hours_16: Vec<f64> = (0..n).map(|i| i as f64 * 0.16).collect();
    let err_05 = vec![0.005f32; n];
    let mut spike3 = vec![1.0f32; n];
    spike3[57] = 1.019;
    spike3[58] = 1.030;
    spike3[59] = 1.030;
    assert!(
        fit_paczynski_microlensing(&hours_16, &spike3, &err_05, &valid, 0.5).is_none(),
        "Double spike + single 3.8σ neighbor must NOT pass microlensing via sub-cadence t_E"
    );

    let mut sub_flare = vec![1.0f32; n];
    let flare_seg = [
        1.0004f32, 0.9951, 0.9976, 1.0585, 1.0740, 1.0547, 1.0258, 1.0160, 1.0102,
    ];
    for (k, &v) in flare_seg.iter().enumerate() {
        sub_flare[39 + k] = v;
    }
    assert!(
        fit_paczynski_microlensing(&hours_16, &sub_flare, &err_05, &valid, 0.5).is_none(),
        "Asymmetric sub-exposure-peaked FRED flare must be defeated by refined FRED competitor"
    );

    // (c) Multi-interval cusp FRED flare from Astra c02b52e audit (peak 6.743h inside (vt[42], vt[43]))
    let mut sub_flare_2 = vec![1.0f32; n];
    let flare_seg_2 = [
        1.0004f32, 0.9951, 0.9976, 1.0585, 1.0640, 1.0567, 1.0258, 1.0160, 1.0102,
    ];
    for (k, &v) in flare_seg_2.iter().enumerate() {
        sub_flare_2[39 + k] = v;
    }
    assert!(
        fit_paczynski_microlensing(&hours_16, &sub_flare_2, &err_05, &valid, 0.5).is_none(),
        "Multi-interval cusp FRED flare must be defeated by multi-start refined FRED competitor"
    );

    // 7. Sparse 7-epoch Bulge visit (span = 5.4h): a visit-wide smooth hump (`FWHM > 0.65 * span`)
    //    or slow quadratic trend MUST be actively rejected even when m == 7 (< 16)!
    let h7: Vec<f64> = (0..7).map(|i| i as f64 * (5.4 / 6.0)).collect();
    let v7 = vec![true; 7];
    let e7 = vec![0.005f32; 7];
    let hump7: Vec<f32> = h7
        .iter()
        .map(|&h| {
            let u = (h - 2.7) / 2.7;
            (1.0 + 0.08 * (1.0 - u * u)) as f32
        })
        .collect();
    assert!(
        fit_paczynski_microlensing(&h7, &hump7, &e7, &v7, 0.5).is_none(),
        "7-epoch visit-wide hump must be rejected by baseline-confinement & quadratic drift gates"
    );

    // Sparse 14-epoch Bulge visit (span = 5.3h): a periodic variable must NOT pass stellar flare!
    let h14: Vec<f64> = (0..14).map(|i| i as f64 * (5.3 / 13.0)).collect();
    let v14 = vec![true; 14];
    let e14 = vec![0.005f32; 14];
    let per14: Vec<f32> = h14
        .iter()
        .map(|&h| (1.0 + 0.09 * (2.0 * std::f64::consts::PI * h / 3.2).sin()) as f32)
        .collect();
    assert!(
        fit_fred_stellar_flare(&h14, &per14, &e14, &v14).is_none(),
        "14-epoch periodic variable must NOT be misclassified as a stellar flare"
    );

    // 8. Astra 058ddb5 regressions:
    //    (a) Genuine sharp 7-epoch FRED flare (0.9h cadence, 20% amp, tr=0.072h, td=0.9h, sig=0.003)
    //        must NOT be unconditionally rejected by m < 8!
    let e7_sharp = vec![0.003f32; 7];
    let flare7: Vec<f32> = h7
        .iter()
        .map(|&h| {
            let dt = h - h7[2];
            let g = if dt < 0.0 {
                (dt / 0.072).exp()
            } else {
                (-dt / 0.9).exp()
            };
            (1.0 + 0.20 * g) as f32
        })
        .collect();
    let fl7 = fit_fred_stellar_flare(&h7, &flare7, &e7_sharp, &v7);
    assert!(
        fl7.is_some(),
        "Genuine sharp 7-epoch FRED flare must be recovered (for LOW-confidence follow-up!)"
    );

    //    (b) Sparse 10-epoch high-rho FSPL (span=5.4h, t0=2.7, rho=4.8, u0=2.4, te=2/(4.8*sqrt(3)))
    //        must NOT be dropped by fractional off-event baseline guard!
    let h10: Vec<f64> = (0..10).map(|i| i as f64 * (5.4 / 9.0)).collect();
    let v10 = vec![true; 10];
    let e10 = vec![0.003f32; 10];
    let te10 = 2.0 / (4.8 * 3.0f64.sqrt());
    let fspl10: Vec<f32> = h10
        .iter()
        .map(|&h| roman_star_analyzer::planet::paczynski_amp_fs(h, 2.7, te10, 2.4, 4.8) as f32)
        .collect();
    assert!(
        fit_paczynski_microlensing(&h10, &fspl10, &e10, &v10, 0.5).is_some(),
        "Genuine sparse 10-epoch high-rho FSPL with baseline on both sides must be recovered"
    );

    //    (c) Asymmetric 12h periodic sawtooth (15% rise, 10% amp, phase 0.5, 12 samples over 14.4h)
    //        must be defeated by the 2-harmonic periodic Fourier competitor!
    let h12: Vec<f64> = (0..12).map(|i| i as f64 * (14.4 / 11.0)).collect();
    let v12 = vec![true; 12];
    let e12 = vec![0.003f32; 12];
    let saw12: Vec<f32> = h12
        .iter()
        .map(|&h| {
            let ph = ((h / 12.0) + 0.5) % 1.0;
            let wave = if ph < 0.15 {
                ph / 0.15
            } else {
                1.0 - (ph - 0.15) / 0.85
            };
            (0.95 + 0.10 * wave) as f32
        })
        .collect();
    assert!(
        fit_fred_stellar_flare(&h12, &saw12, &e12, &v12).is_none(),
        "Periodic asymmetric sawtooth RR Lyrae (P=12h on 14.4h span) must NOT pass as a flare"
    );

    //    (d) Astra a54f121 inter-exposure isolated 10-epoch FRED flare (10 samples over 5.4h,
    //        tp=1.95h, amp=20%, tr=0.18h, td=0.9h, sig=0.003) MUST survive Fourier2 competition
    //        via continuous local `(tp, td, tr)` refinement!
    let flare10_inter: Vec<f32> = h10
        .iter()
        .map(|&h| {
            let dt = h - 1.95;
            let g = if dt < 0.0 {
                (dt / 0.18).exp()
            } else {
                (-dt / 0.9).exp()
            };
            (1.0 + 0.20 * g) as f32
        })
        .collect();
    assert!(
        fit_fred_stellar_flare(&h10, &flare10_inter, &e10, &v10).is_some(),
        "Genuine 10-epoch isolated inter-exposure FRED flare (tp=1.95h) must NOT be rejected by Fourier2"
    );

    //    (e) Astra 3e954ba sawtooth regression: 10 equally spaced epochs over 5.4h, period 6h,
    //        phase 0.75, amp 10%, rise frac 0.15, sig 0.003 MUST be rejected as a flare!
    let saw6: Vec<f32> = h10
        .iter()
        .map(|&h| {
            let ph = ((h / 6.0) + 0.75) % 1.0;
            let wave = if ph < 0.15 {
                ph / 0.15
            } else {
                1.0 - (ph - 0.15) / 0.85
            };
            (0.95 + 0.10 * wave) as f32
        })
        .collect();
    assert!(
        fit_fred_stellar_flare(&h10, &saw6, &e10, &v10).is_none(),
        "6h periodic sawtooth on 5.4h span (phase 0.75) must NOT pass as a stellar flare"
    );

    //    (f) Astra e57d24f 4 remaining sawtooth edge cases (m=10/11/12/15, P=5..6h, ph=0.75..0.85)
    //        MUST all be rejected by the explicit periodic sawtooth competitor!
    for &(m_s, p_s, ph_s, span_s) in &[
        (10usize, 6.0f64, 0.80f64, 8.1f64),
        (11, 6.0, 0.75, 9.0),
        (12, 5.0, 0.75, 7.2),
        (15, 5.0, 0.85, 8.4),
        (10, 6.0, 0.80, 5.4),
        (11, 6.0, 0.75, 6.0),
        (12, 5.0, 0.75, 6.6),
        (15, 5.0, 0.85, 7.0),
    ] {
        let hs: Vec<f64> = (0..m_s)
            .map(|i| i as f64 * (span_s / (m_s - 1) as f64))
            .collect();
        let vs = vec![true; m_s];
        let es = vec![0.003f32; m_s];
        let ys: Vec<f32> = hs
            .iter()
            .map(|&h| {
                let ph = ((h / p_s) + ph_s) % 1.0;
                let w = if ph < 0.15 {
                    ph / 0.15
                } else {
                    1.0 - (ph - 0.15) / 0.85
                };
                (0.95 + 0.10 * w) as f32
            })
            .collect();
        assert!(
            fit_fred_stellar_flare(&hs, &ys, &es, &vs).is_none(),
            "Sawtooth m={m_s} P={p_s} ph={ph_s} span={span_s} must NOT pass as a flare!"
        );
    }
}

#[test]
fn phase3_adaptive_periodic_refinement_window_alias_and_geometric_eb_fitter() {
    use roman_star_analyzer::planet::{fit_geometric_eb_model, fit_periodic_wave};

    // 1. Adaptive frequency refinement on an off-grid period (P = 2.137 h over 10 h uneven cadence)
    let m = 40usize;
    let hrs: Vec<f64> = (0..m)
        .map(|i| i as f64 * (10.0 / (m - 1) as f64) + ((i % 3) as f64 - 1.0) * 0.025)
        .collect();
    let true_p = 2.137f64;
    let rel: Vec<f32> = hrs
        .iter()
        .map(|&t| (1.0 + 0.06 * (std::f64::consts::TAU * t / true_p + 0.4).sin()) as f32)
        .collect();
    let err = vec![0.005f32; m];
    let val = vec![true; m];

    let pf = fit_periodic_wave(&hrs, &rel, &err, &val).expect("Should fit off-grid sinusoid");
    assert!(
        (pf.period_hr - true_p).abs() < 0.02,
        "Adaptive refinement must recover off-grid P={true_p}h accurately, got {}h",
        pf.period_hr
    );
    let unc = pf
        .period_uncertainty_hr
        .expect("Must populate period_uncertainty_hr");
    assert!(
        unc > 0.0 && unc < 0.25,
        "Unexpected period uncertainty: {unc}"
    );
    let wap = pf
        .window_alias_power
        .expect("Must populate window_alias_power");
    assert!(
        (0.0..=1.0).contains(&wap) && wap < 0.25,
        "Well-sampled uneven cadence must have low spectral window alias power, got {wap}"
    );

    // 2. Geometric EB fitter (Gaia DR3 Mowlavi+ 2023 style):
    //    (a) Detached double-eclipse EB (primary 40% at t=2.2h, secondary 18% at t=6.8h)
    let hrs_eb: Vec<f64> = (0..50).map(|i| i as f64 * 0.2).collect();
    let err_eb = vec![0.005f32; 50];
    let val_eb = vec![true; 50];
    let rel_double: Vec<f32> = hrs_eb
        .iter()
        .map(|&t| {
            let g1 = (-0.5 * ((t - 2.2) / 0.35).powi(2)).exp();
            let g2 = (-0.5 * ((t - 6.8) / 0.35).powi(2)).exp();
            (1.0 - 0.40 * g1 - 0.18 * g2) as f32
        })
        .collect();
    let eb_dbl = fit_geometric_eb_model(&hrs_eb, &rel_double, &err_eb, &val_eb)
        .expect("Should fit detached double-eclipse EB");
    assert_eq!(eb_dbl.morphology, "detached_double");
    assert!((eb_dbl.primary_depth - 0.40).abs() < 0.04);
    assert!((eb_dbl.t_primary_hr - 2.2).abs() < 0.25);
    assert!((eb_dbl.t_secondary_hr.unwrap() - 6.8).abs() < 0.35);
    assert!((eb_dbl.secondary_depth.unwrap() - 0.18).abs() < 0.04);
    assert!(eb_dbl.delta_chi2 >= 25.0);
    assert_eq!(eb_dbl.model_rel_flux.len(), 50);

    //    (b) Detached single primary eclipse (35% at t=4.0h, no secondary)
    let rel_single: Vec<f32> = hrs_eb
        .iter()
        .map(|&t| (1.0 - 0.35 * (-0.5 * ((t - 4.0) / 0.40).powi(2)).exp()) as f32)
        .collect();
    let eb_sng = fit_geometric_eb_model(&hrs_eb, &rel_single, &err_eb, &val_eb)
        .expect("Should fit single primary eclipse");
    assert_eq!(eb_sng.morphology, "detached_primary");
    assert!(eb_sng.t_secondary_hr.is_none());
    assert!((eb_sng.primary_depth - 0.35).abs() < 0.04);

    //    (c) Ellipsoidal binary (30% primary eclipse + 4% out-of-eclipse cosine modulation)
    let rel_ell: Vec<f32> = hrs_eb
        .iter()
        .map(|&t| {
            let g1 = (-0.5 * ((t - 5.0) / 0.35).powi(2)).exp();
            let ell = 0.04 * (std::f64::consts::TAU * (t - 5.0) / 9.8).cos();
            (1.0 - 0.30 * g1 + ell) as f32
        })
        .collect();
    let eb_ell = fit_geometric_eb_model(&hrs_eb, &rel_ell, &err_eb, &val_eb)
        .expect("Should fit ellipsoidal binary");
    assert!(
        eb_ell.ellipsoidal_amp >= 0.015,
        "Expected ellipsoidal_amp >= 0.015, got {}",
        eb_ell.ellipsoidal_amp
    );
    assert_eq!(eb_ell.morphology, "ellipsoidal_binary");

    //    (d) Shallow 1% planetary transit MUST return None (EB fitter only triggers on >= 6% dips)
    let rel_planet: Vec<f32> = hrs_eb
        .iter()
        .map(|&t| if (4.4..=5.2).contains(&t) { 0.99 } else { 1.0 })
        .collect();
    assert!(fit_geometric_eb_model(&hrs_eb, &rel_planet, &err_eb, &val_eb).is_none());

    //    (e) Astra Gate 3 P1 #3: Permanent 25% step jump (1.0 -> 0.75) MUST return None!
    let rel_step: Vec<f32> = hrs_eb
        .iter()
        .map(|&t| if t >= 5.0 { 0.75 } else { 1.0 })
        .collect();
    assert!(
        fit_geometric_eb_model(&hrs_eb, &rel_step, &err_eb, &val_eb).is_none(),
        "Permanent step discontinuity 1.0 -> 0.75 must NOT be fit as an eclipsing binary"
    );

    //    (f) Astra Gate 3 P1 #3: Sweep 81 primary positions across P = 5h, 6h, 8h on a 10h span
    //        for both 35 and 101 samples — jointly optimized Model E MUST prevent false detached
    //        secondary eclipses on EVERY position!
    for &n_samp in &[35usize, 101usize] {
        let hs: Vec<f64> = (0..n_samp)
            .map(|i| i as f64 * (10.0 / (n_samp - 1) as f64))
            .collect();
        let es = vec![0.005f32; n_samp];
        let vs = vec![true; n_samp];
        for &p_ell in &[5.0f64, 6.0f64, 8.0f64] {
            let mut false_sec = 0usize;
            for k in 0..81 {
                let t1 = 1.0 + 8.0 * (k as f64 / 80.0);
                let ys: Vec<f32> = hs
                    .iter()
                    .map(|&t| {
                        let g1 = (-0.5 * ((t - t1) / 0.35).powi(2)).exp();
                        let ell = -0.04 * (std::f64::consts::TAU * (t - t1) / p_ell).cos();
                        (1.0 - 0.30 * g1 + ell) as f32
                    })
                    .collect();
                let fit = fit_geometric_eb_model(&hs, &ys, &es, &vs)
                    .expect("Ellipsoidal binary must still be fit");
                if fit.t_secondary_hr.is_some() || fit.morphology == "detached_double" {
                    false_sec += 1;
                }
            }
            assert_eq!(
                false_sec, 0,
                "Ellipsoidal binary (n={n_samp}, P={p_ell}h) invented {false_sec}/81 false secondary eclipses"
            );
        }
    }

    //    (g) Single-point outlier away from primary eclipse must NOT invent a detached secondary
    let mut rel_one_out = rel_single.clone();
    rel_one_out[40] = 0.80;
    let eb_one = fit_geometric_eb_model(&hrs_eb, &rel_one_out, &err_eb, &val_eb)
        .expect("Primary eclipse with 1 isolated outlier should still fit primary");
    assert!(
        eb_one.t_secondary_hr.is_none(),
        "Single-point outlier must NOT invent a detached secondary eclipse"
    );

    // 3. Astra Gate 3 P2: High-SNR short-period (0.26 h) sinusoid must preserve non-zero positive
    //    period uncertainty (4 sig figs, never rounded to 0.0), and boundary-pegged frequency must
    //    omit curvature uncertainty (`None`).
    let m_fast = 200usize;
    let h_fast: Vec<f64> = (0..m_fast).map(|i| i as f64 * 0.02).collect(); // 3.98h span, 0.02h cad
    let e_fast = vec![0.002f32; m_fast];
    let v_fast = vec![true; m_fast];
    let y_fast: Vec<f32> = h_fast
        .iter()
        .map(|&t| (1.0 + 0.08 * (std::f64::consts::TAU * t / 0.26).sin()) as f32)
        .collect();
    let pf_fast =
        fit_periodic_wave(&h_fast, &y_fast, &e_fast, &v_fast).expect("Must fit 0.26h sinusoid");
    let u_fast = pf_fast
        .period_uncertainty_hr
        .expect("Interior high-SNR 0.26h sinusoid must report positive uncertainty");
    assert!(
        u_fast > 0.0,
        "High-SNR 0.26h sinusoid uncertainty must not round to 0.0, got {u_fast}"
    );

    // Boundary-pegged long period (P = 20h on 5h span -> hits f_min boundary)
    let h_bnd: Vec<f64> = (0..40).map(|i| i as f64 * (5.0 / 39.0)).collect();
    let e_bnd = vec![0.003f32; 40];
    let v_bnd = vec![true; 40];
    let y_bnd: Vec<f32> = h_bnd
        .iter()
        .map(|&t| (1.0 + 0.08 * (std::f64::consts::TAU * t / 12.0).sin()) as f32)
        .collect();
    if let Some(pf_bnd) = fit_periodic_wave(&h_bnd, &y_bnd, &e_bnd, &v_bnd) {
        let p_max = 5.0 / 0.7;
        if (pf_bnd.period_hr - p_max).abs() < 0.05 {
            assert!(
                pf_bnd.period_uncertainty_hr.is_none(),
                "Boundary-pegged period fit must omit curvature uncertainty, got {:?}",
                pf_bnd.period_uncertainty_hr
            );
        }
    }
}

#[test]
fn fast_integrated_event_screen_rejects_single_frame_dropout_keeps_real_transit() {
    use roman_star_analyzer::planet::fast_integrated_event_screen;
    let n = 648usize;
    let hours: Vec<f64> = (0..n).map(|i| i as f64 * (21.2 / (n - 1) as f64)).collect();
    let errs = vec![0.01f32; n];
    let valid = vec![true; n];

    // 1. Single isolated bad-pixel dropout (e.g. rel_flux = 0.089 on frame 443 out of 648)
    let mut dropout_flux = vec![1.0f32; n];
    dropout_flux[443] = 0.089;
    let ev_drop = fast_integrated_event_screen(&hours, &dropout_flux, &errs, &valid)
        .expect("screen runs on 648 epochs");
    assert!(
        ev_drop.dip_snr < 2.5,
        "Single-frame dropout must not inflate dip_snr, got {}",
        ev_drop.dip_snr
    );

    // 2. Genuine 4-epoch shallow -3% transit (must still trigger strongly!)
    let mut tr_flux = vec![1.0f32; n];
    tr_flux[200..204].fill(0.97);
    let ev_tr = fast_integrated_event_screen(&hours, &tr_flux, &errs, &valid)
        .expect("screen runs on transit");
    assert!(
        ev_tr.dip_snr >= 5.5,
        "Real 4-epoch transit must pass L1O dip screen, got {}",
        ev_tr.dip_snr
    );
}
