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
        flux.push(if in_tr { (1.0 - true_depth) as f32 } else { 1.0 });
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
