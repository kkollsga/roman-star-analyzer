use roman_star_analyzer::planet::{
    analyze_light_curve, fit_paczynski_microlensing, fit_transit_bls, paczynski_amp,
};
use roman_star_analyzer::timeseries::{Affine2D, PointPair};

#[test]
fn affine2d_recovers_rotation_scale_and_shift() {
    // True transform: small roll (0.04 deg), anisotropic scale, and dither shift.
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
    // 24 hours sampled every 0.25h -> 97 epochs, periodic Hot Jupiter with P=6.0h, depth=1.05%.
    let n = 97usize;
    let period = 6.0f64;
    let t0 = 2.5f64;
    let dur = 0.6f64;
    let true_depth = 0.0105f64;

    let mut hours = Vec::with_capacity(n);
    let mut flux = Vec::with_capacity(n);
    let mut err = Vec::with_capacity(n);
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

    let fit = fit_transit_bls(&hours, &flux, &err, 1.0).expect("should detect Hot Jupiter transit");
    assert!(
        fit.bls_snr >= 10.0,
        "Expected high SNR, got {}",
        fit.bls_snr
    );
    assert!(
        (fit.depth - true_depth).abs() < 0.002,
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
}

#[test]
fn paczynski_recovers_microlensing_and_planetary_caustic_anomaly() {
    // 32 epochs spanning 15.5h with a Paczyński event (t0=8.0h, tE=4.0h, u0=0.35)
    // plus a sharp +25% planetary caustic spike at epoch 20 (t=10.0h).
    let n = 32usize;
    let t0 = 8.0f64;
    let te = 4.0f64;
    let u0 = 0.35f64;

    let mut hours = Vec::with_capacity(n);
    let mut flux = Vec::with_capacity(n);
    let mut err = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f64 * 0.5;
        let mut amp = paczynski_amp(t, t0, te, u0);
        if i == 20 {
            amp += 0.30; // planetary caustic spike
        }
        hours.push(t);
        flux.push(amp as f32);
        err.push(0.015);
    }

    let fit = fit_paczynski_microlensing(&hours, &flux, &err, 0.5)
        .expect("should detect Paczyński microlensing event");
    assert!(
        fit.delta_chi2 >= 50.0,
        "Expected strong delta_chi2, got {}",
        fit.delta_chi2
    );
    assert!(
        fit.a_max > 2.0 && fit.a_max < 4.5,
        "Expected A_max ~ 3.0, got {}",
        fit.a_max
    );
    assert!(
        fit.anomaly_snr >= 4.5,
        "Expected planetary caustic anomaly >= 4.5 sigma, got {}",
        fit.anomaly_snr
    );
    assert!(
        fit.est_mass_ratio_q.is_some() && fit.est_mass_earth.is_some(),
        "Expected mass ratio q and Earth mass estimate"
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
    let analysis = analyze_light_curve(&hours, &flux, &err, 1.0, 0.5);
    assert!(analysis.transit.is_none());
    assert!(analysis.microlensing.is_none());
}
