use roman_star_analyzer::archive::{
    decode_epoch_records, decode_stamp_cube, encode_epoch_records, encode_stamp_cube,
    f16_bits_to_f32, f32_to_f16_bits, ApertureChoice, ArchiveEpochEntry, ArchiveManifest,
    ArchiveStar, RawStarEpoch, RomanArchive, ARCHIVE_SCHEMA_VERSION,
};
use roman_star_analyzer::timeseries::{reanalyze_archive, Affine2D, ReanalyzeConfig, STAMP_SIZE};
use std::fs;
use std::path::PathBuf;

#[test]
fn f16_roundtrip_preserves_science_fluxes() {
    let vals = [
        0.0f32, -0.0, 1.0, -1.5, 0.0025, 12.75, 482.5, -245.25, 18420.0,
    ];
    for &v in &vals {
        let rt = f16_bits_to_f32(f32_to_f16_bits(v));
        let tol = (v.abs() * 0.002).max(1e-4);
        assert!(
            (rt - v).abs() <= tol,
            "f16 mismatch for {v}: got {rt} (tol {tol})"
        );
    }
    // Large finite flux clamps cleanly to max finite f16 instead of Inf.
    let clamped = f16_bits_to_f32(f32_to_f16_bits(120_000.0));
    assert!(clamped.is_finite() && clamped >= 65_000.0);
}

#[test]
fn rce1_and_rcs1_lz4_roundtrip() {
    let recs: Vec<RawStarEpoch> = (0..128)
        .map(|i| RawStarEpoch {
            flux_r15: 800.0 + i as f32,
            flux_r25: 1000.0 + i as f32 * 1.5,
            flux_r35: 1080.0 + i as f32 * 1.6,
            flux_err: 3.25,
            sky_bg: 14.5,
            dx_px: (i as f32 - 64.0) * 0.002,
            dy_px: (64.0 - i as f32) * 0.001,
            dq_flags: if i == 5 { 0x04 } else { 0 },
            flags: RawStarEpoch::FLAG_IN_BOUNDS | RawStarEpoch::FLAG_DQ_CLEAN,
        })
        .collect();

    let encoded = encode_epoch_records(&recs);
    let decoded = decode_epoch_records(&encoded).expect("decode RCE1");
    assert_eq!(decoded.len(), recs.len());
    for (a, b) in recs.iter().zip(decoded.iter()) {
        assert_eq!(a.flux_r15, b.flux_r15);
        assert_eq!(a.flux_r25, b.flux_r25);
        assert_eq!(a.flux_r35, b.flux_r35);
        assert_eq!(a.flux_err, b.flux_err);
        assert_eq!(a.sky_bg, b.sky_bg);
        assert_eq!(a.dx_px, b.dx_px);
        assert_eq!(a.dy_px, b.dy_px);
        assert_eq!(a.dq_flags, b.dq_flags);
        assert_eq!(a.flags, b.flags);
    }

    let stamps: Vec<Vec<f32>> = (0..32)
        .map(|i| {
            (0..STAMP_SIZE * STAMP_SIZE)
                .map(|k| (i as f32) * 0.5 + (k as f32) * 0.1 - 5.0)
                .collect()
        })
        .collect();
    let enc_s = encode_stamp_cube(STAMP_SIZE, &stamps);
    let (sz, dec_s) = decode_stamp_cube(&enc_s).expect("decode RCS1");
    assert_eq!(sz, STAMP_SIZE);
    assert_eq!(dec_s.len(), stamps.len());
    for (a, b) in stamps[7].iter().zip(dec_s[7].iter()) {
        assert!((a - b).abs() < 0.05, "stamp mismatch {a} vs {b}");
    }
}

#[test]
fn offline_reanalyze_switches_apertures_and_recovers_transit() {
    let dir = PathBuf::from(format!("/tmp/roman_archive_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);

    let archive = RomanArchive::open_or_create(&dir).expect("create archive");
    let n_stars = 40usize;
    let n_epochs = 16usize;

    let catalog: Vec<ArchiveStar> = (0..n_stars)
        .map(|id| ArchiveStar {
            id,
            x_ref: 100.0 + (id % 8) as f64 * 120.0,
            y_ref: 100.0 + (id / 8) as f64 * 120.0,
            ra_deg: Some(268.0),
            dec_deg: Some(-29.0),
            ref_flux_r15: 1600.0,
            ref_flux_r25: 2000.0,
            ref_flux_r35: 2100.0,
            ref_snr: 120.0,
            fwhm_px: 1.5,
            sharpness: 0.7,
            roundness: 0.01,
            psf_chi2: 1.1,
            is_extended: false,
        })
        .collect();
    archive.save_catalog(&catalog).expect("save catalog");

    let mut manifest = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: env!("CARGO_PKG_VERSION").to_string(),
        filter: Some("F146".to_string()),
        ra_v1: Some(268.0),
        dec_v1: Some(-29.0),
        pixel_scale_arcsec: 0.11,
        pixel_area_sr: (0.11f64 / 3600.0).to_radians().powi(2),
        stamp_size: STAMP_SIZE,
        master_obs_id: "sim_ep_000".to_string(),
        master_stars_count: n_stars,
        stamps_archived: true,
        raw_bytes_ingested_total: (n_epochs as u64) * 200_000_000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };

    let center_px = (STAMP_SIZE / 2) * STAMP_SIZE + (STAMP_SIZE / 2);
    for ei in 0..n_epochs {
        // Simulate a 4% global throughput drift that differential zeropointing must remove,
        // plus a crisp 2.5% transit on Star #0 during epochs 8, 9, 10!
        let zp_true = 1.0 + 0.04 * ((ei as f32) * 0.4).sin();
        let in_transit = (8..=10).contains(&ei);

        let mut recs = Vec::with_capacity(n_stars);
        let mut stamps = Vec::with_capacity(n_stars);
        for si in 0..n_stars {
            let mult = if si == 0 && in_transit { 0.975 } else { 1.0 };
            let raw_scale = mult / zp_true;
            recs.push(RawStarEpoch {
                flux_r15: 1600.0 * raw_scale,
                flux_r25: 2000.0 * raw_scale,
                flux_r35: 2100.0 * raw_scale,
                flux_err: 4.0 / zp_true,
                sky_bg: 10.0,
                dx_px: 0.02,
                dy_px: -0.01,
                dq_flags: 0,
                flags: RawStarEpoch::FLAG_IN_BOUNDS | RawStarEpoch::FLAG_DQ_CLEAN,
            });
            let mut st = vec![0.0f32; STAMP_SIZE * STAMP_SIZE];
            st[center_px] = 500.0 * raw_scale;
            stamps.push(st);
        }

        let obs_id = format!("sim_ep_{ei:03}");
        let epoch_file = archive.save_epoch_records(&obs_id, &recs).unwrap();
        let stamp_file = archive
            .save_epoch_stamps(&obs_id, STAMP_SIZE, &stamps)
            .unwrap();
        manifest.epochs.push(ArchiveEpochEntry {
            obs_id,
            source_uri: format!("s3://mock/{ei}.asdf"),
            start_time: format!("2027-03-01T{:02}:00:00", ei),
            hours_since_start: ei as f64,
            filter: Some("F146".to_string()),
            raw_bytes: 200_000_000,
            epoch_file,
            stamp_file: Some(stamp_file),
            affine: Affine2D::identity(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.05,
            matched_align_stars: 40,
            global_sky_bg: 10.0,
            zeropoint_r25_est: zp_true as f64,
        });
    }
    archive.save_manifest(&mut manifest).unwrap();

    // Verify status report ledger.
    let status = archive.status_report().expect("status report");
    assert_eq!(status.epochs_ingested, n_epochs);
    assert!(status.compression_ratio > 1000.0);

    // Reanalyze offline on BOTH r25 and r15 apertures!
    for ap in [
        ApertureChoice::R25,
        ApertureChoice::R15,
        ApertureChoice::R35,
    ] {
        let cfg = ReanalyzeConfig {
            aperture: ap,
            top_candidates: 5,
            min_chi2_red: 2.0,
            sys_floor_frac: 0.003,
            export_csv: false,
        };
        let (summary, packets) = reanalyze_archive(&archive, &cfg).expect("reanalyze");
        assert_eq!(summary.aperture_used, ap.as_str());
        assert_eq!(summary.epochs_processed, n_epochs);
        assert!(
            summary.median_quiet_rms_pct < 0.05,
            "Zeropointing should flatten quiet stars, got {}%",
            summary.median_quiet_rms_pct
        );
        assert!(!packets.is_empty(), "Star #0 transit should be flagged");
        let p0 = &packets[0];
        assert_eq!(p0.star_id, 0);
        assert_eq!(p0.vetting_status, "PASS");
        assert_eq!(p0.classification, "transit_candidate");
        assert!(p0.planet_analysis.transit.is_some());
        assert!(
            p0.stamp_diff[center_px] < -5.0,
            "Expected negative center diff stamp, got {}",
            p0.stamp_diff[center_px]
        );
    }

    let _ = fs::remove_dir_all(&dir);
}
