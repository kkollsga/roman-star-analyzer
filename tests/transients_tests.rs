use roman_star_analyzer::archive::{
    sha256_hex, ApertureChoice, ArchiveEpochEntry, ArchiveManifest, ArchiveStar, ExtractionProfile,
    RawStarEpoch, RomanArchive, ARCHIVE_SCHEMA_VERSION,
};
use roman_star_analyzer::planet::{analyze_light_curve, DiscoveryGroup, EvidenceBadge};
use roman_star_analyzer::registry::query_tns_cache;
use roman_star_analyzer::share::{build_community_inventory, VerificationReceipt};
use roman_star_analyzer::timeseries::{
    classify_7group_signal, reanalyze_archive, Affine2D, ReanalyzeConfig,
};
use roman_star_analyzer::transients::{
    decode_rctd1, encode_rctd1, find_new_source_transients, link_movers_from_archive,
    link_visits_cross_match, Rctd1Detection, Rctd1Epoch, RefDiffFrame, TRANSIENT_FLAG_BLANK_SKY,
};
use std::fs;
use std::path::PathBuf;

fn make_temp_dir(label: &str) -> PathBuf {
    let dir = PathBuf::from(format!(
        "/tmp/roman_transients_{label}_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_quiet_rec(flux: f32) -> RawStarEpoch {
    RawStarEpoch {
        flux_r15: flux * 0.8,
        flux_r25: flux,
        flux_r35: flux * 1.1,
        err_r15: (flux * 0.002).max(0.5),
        err_r25: (flux * 0.002).max(0.5),
        err_r35: (flux * 0.0025).max(0.5),
        sky_bg: 10.0,
        sky_rms: 0.2,
        dx_px: 0.01,
        dy_px: -0.01,
        dq_r15: 0,
        dq_r25: 0,
        dq_r35: 0,
        flags: RawStarEpoch::FLAG_IN_BOUNDS
            | RawStarEpoch::FLAG_CLEAN_R15
            | RawStarEpoch::FLAG_CLEAN_R25
            | RawStarEpoch::FLAG_CLEAN_R35
            | RawStarEpoch::FLAG_HAS_PSF_DIA
            | RawStarEpoch::FLAG_HAS_DIA,
        flux_psf: flux * 0.95,
        err_psf: (flux * 0.002).max(0.5),
        flux_dia: flux * 0.95,
        err_dia: (flux * 0.002).max(0.5),
    }
}

#[test]
fn rctd1_and_ref_diff_roundtrip_and_tamper_detection() {
    let dir = make_temp_dir("rctd1_rt");
    let arc = RomanArchive::open_or_create(&dir).unwrap();
    let stars = vec![ArchiveStar {
        id: 0,
        x_ref: 200.0,
        y_ref: 200.0,
        ra_deg: Some(80.6),
        dec_deg: Some(-69.3),
        ref_flux_r15: 800.0,
        ref_flux_r25: 1000.0,
        ref_flux_r35: 1100.0,
        ref_snr: 80.0,
        fwhm_px: 1.9,
        sharpness: 0.45,
        roundness: 0.05,
        psf_chi2: 1.0,
        is_extended: false,
    }];
    let cat_digest = arc.save_catalog(&stars).unwrap();
    let (ef, psha, asha) = arc
        .save_epoch_records("ep_000", &[make_quiet_rec(1000.0)])
        .unwrap();

    let ep_rctd = Rctd1Epoch {
        mjd_mid: 61373.5,
        sky_sigma: 1.25,
        p_t: 7.5,
        catalog_digest_prefix: *b"0123456789abcdef",
        detections: vec![Rctd1Detection {
            x_ref: 512.25,
            y_ref: 740.75,
            ra_deg: 80.612345,
            dec_deg: -69.342100,
            flux: 420.5,
            snr: 18.4,
            ref_flux: 0.2,
            peak_conc: 0.32,
            roundness: 0.04,
            neg_dipole_ratio: 0.05,
            nearest_star_sep_px: 18.0,
            flags: TRANSIENT_FLAG_BLANK_SKY,
            stamp_9x9: vec![12.5f32; 81],
        }],
    };
    let encoded = encode_rctd1(&ep_rctd);
    let decoded = decode_rctd1(&encoded).unwrap();
    assert_eq!(decoded.detections.len(), 1);
    assert!((decoded.mjd_mid - 61373.5).abs() < 1e-6);
    assert!((decoded.detections[0].ra_deg - 80.612345).abs() < 1e-7);
    assert_eq!(decoded.detections[0].stamp_9x9.len(), 81);

    let (tf, tsha) = arc.save_epoch_transients("ep_000", &ep_rctd).unwrap();
    let loaded = arc.load_epoch_transients(&tf).unwrap();
    assert_eq!(loaded.detections.len(), 1);

    // RefDiffFrame LZ4 roundtrip
    let rf = RefDiffFrame {
        width: 16,
        height: 16,
        frames_combined: 5,
        sky_sigma: 0.8,
        ref_med: vec![10.0f32; 256],
        ref_mad: vec![0.8f32; 256],
        valid: vec![1u8; 256],
        ref_local_bgs: vec![10.0f32; 1],
        ref_flux_psf: vec![950.0f32; 1],
    };
    let rf_digest = rf.save(&dir).unwrap();
    let rf_loaded = RefDiffFrame::load(&dir).unwrap();
    assert_eq!(rf_loaded.width, 16);
    assert_eq!(rf_loaded.frames_combined, 5);
    assert!((rf_loaded.ref_med[0] - 10.0).abs() < 1e-5);

    let profile = ExtractionProfile::default();
    let mut manifest = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: "roman-l2-v4-mjy-rce3".into(),
        profile_digest: profile.digest(),
        extraction_profile: profile,
        catalog_digest: cat_digest,
        snapshot_digest: String::new(),
        filter: Some("F146".into()),
        detector: Some("WFI04".into()),
        ra_v1: Some(80.6),
        dec_v1: Some(-69.3),
        pixel_area_sr: 2.84e-13,
        pixel_scale_arcsec: 0.11,
        stamp_size: 15,
        master_obs_id: "ep_000".into(),
        master_stars_count: 1,
        total_detected_ref_stars: 1,
        stamps_archived: false,
        transients_archived: true,
        ref_frame_digest: Some(rf_digest),
        raw_bytes_ingested_total: 1000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: vec![ArchiveEpochEntry {
            obs_id: "ep_000".into(),
            source_uri: "https://stpubdata.s3.amazonaws.com/roman/public/1018/L2/r0101802001001001001_0001_wfi04_f146_cal.asdf".into(),
            start_time: "2026-11-29T10:00:00Z".into(),
            mid_time: Some("2026-11-29T10:00:50Z".into()),
            exp_time_s: Some(100.0),
            hours_since_start: 0.0,
            filter: Some("F146".into()),
            detector: Some("WFI04".into()),
            conversion_megajanskys: Some(0.215),
            raw_bytes: 1000,
            input_sha256: "a".repeat(64),
            input_etag: None,
            input_version_id: None,
            epoch_file: ef,
            payload_sha256: psha,
            artifact_sha256: asha,
            stamp_file: None,
            stamp_sha256: None,
            transient_file: Some(tf.clone()),
            transient_sha256: Some(tsha),
            transient_count: Some(1),
            affine: Affine2D::identity(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.0,
            matched_align_stars: 1,
            global_sky_bg: 10.0,
            zeropoint_r25_est: 1.0,
            alignment_accepted: true,
        }],
    };
    arc.save_manifest(&mut manifest).unwrap();
    let val_ok = arc.validate().unwrap();
    assert!(
        val_ok.valid,
        "Valid RCTD1 archive must pass: {:?}",
        val_ok.errors
    );

    // Tamper 1 byte in transient file -> validate() MUST reject!
    let tpath = dir.join(&tf);
    let mut raw = fs::read(&tpath).unwrap();
    raw[0] ^= 0xFF;
    fs::write(&tpath, raw).unwrap();
    let val_bad = arc.validate().unwrap();
    assert!(
        !val_bad.valid,
        "Tampered RCTD1 file MUST fail archive validation"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn offline_movers_crossing_veto_and_stationary_supernova_detection() {
    let dir = make_temp_dir("movers_sn");
    let arc = RomanArchive::open_or_create(&dir).unwrap();

    // 40 quiet stars; star #3 sits at (600.0, 500.0) where the asteroid crosses on epoch 4!
    let stars: Vec<ArchiveStar> = (0..40)
        .map(|id| {
            let (x, y) = if id == 3 {
                (600.0, 500.0)
            } else {
                (
                    100.0 + (id % 8) as f64 * 40.0,
                    100.0 + (id / 8) as f64 * 40.0,
                )
            };
            ArchiveStar {
                id,
                x_ref: x,
                y_ref: y,
                ra_deg: Some(268.5 + x * 0.00003),
                dec_deg: Some(-28.7 + y * 0.00003),
                ref_flux_r15: 800.0,
                ref_flux_r25: 1000.0,
                ref_flux_r35: 1100.0,
                ref_snr: 90.0,
                fwhm_px: 1.9,
                sharpness: 0.45,
                roundness: 0.05,
                psf_chi2: 1.0,
                is_extended: false,
            }
        })
        .collect();
    let cat_digest = arc.save_catalog(&stars).unwrap();
    let profile = ExtractionProfile::default();
    let mut manifest = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: "roman-l2-v4-mjy-rce3".into(),
        profile_digest: profile.digest(),
        extraction_profile: profile,
        catalog_digest: cat_digest,
        snapshot_digest: String::new(),
        filter: Some("F146".into()),
        detector: Some("WFI14".into()),
        ra_v1: Some(268.5),
        dec_v1: Some(-28.7),
        pixel_area_sr: 2.84e-13,
        pixel_scale_arcsec: 0.11,
        stamp_size: 15,
        master_obs_id: "ep_000".into(),
        master_stars_count: stars.len(),
        total_detected_ref_stars: stars.len(),
        stamps_archived: false,
        transients_archived: true,
        ref_frame_digest: None,
        raw_bytes_ingested_total: 8000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };

    // 8 epochs spaced by 0.25h (2 hours total):
    // - Asteroid moves at +200 px/hr in X, +40 px/hr in Y, passing (600.0, 500.0) at epoch 4 (t = 1.0h)!
    // - Stationary blank-sky supernova appears at (1500.0, 1500.0) on epochs 3..=7 (5 epochs, SNR 16)!
    // - Star #3 gets a +25% spike on epoch 4 caused by the asteroid passing through its aperture!
    // - Star #5 gets a 5.0-mag classical nova outburst (`amp_mag > 4.0`) on epochs 5..=7!
    for ei in 0..8usize {
        let hrs = ei as f64 * 0.25;
        let recs: Vec<RawStarEpoch> = (0..stars.len())
            .map(|id| {
                if id == 3 && ei == 4 {
                    make_quiet_rec(1250.0)
                } else if id == 5 && ei >= 5 {
                    // ~5.0 mag brightening (100x flux!) — previously dropped by amp_mag <= 4.0 cap!
                    make_quiet_rec(100_000.0)
                } else {
                    make_quiet_rec(1000.0)
                }
            })
            .collect();
        let obs_id = format!("ep_{ei:03}");
        let (ef, psha, asha) = arc.save_epoch_records(&obs_id, &recs).unwrap();

        let ax = 400.0 + 200.0 * hrs;
        let ay = 460.0 + 40.0 * hrs;
        let mut dets = vec![Rctd1Detection {
            x_ref: ax as f32,
            y_ref: ay as f32,
            ra_deg: 268.5 + ax * 0.00003,
            dec_deg: -28.7 + ay * 0.00003,
            flux: 250.0,
            snr: 21.0,
            ref_flux: 0.0,
            peak_conc: 0.30,
            roundness: 0.03,
            neg_dipole_ratio: 0.05,
            nearest_star_sep_px: 20.0,
            flags: TRANSIENT_FLAG_BLANK_SKY,
            stamp_9x9: vec![20.0f32; 81],
        }];
        if ei >= 3 {
            dets.push(Rctd1Detection {
                x_ref: 1500.1 + (ei as f32) * 0.01,
                y_ref: 1500.2,
                ra_deg: 268.545,
                dec_deg: -28.655,
                flux: 310.0,
                snr: 16.5,
                ref_flux: 0.1,
                peak_conc: 0.31,
                roundness: 0.02,
                neg_dipole_ratio: 0.04,
                nearest_star_sep_px: 35.0,
                flags: TRANSIENT_FLAG_BLANK_SKY,
                stamp_9x9: vec![30.0f32; 81],
            });
        }
        let rctd = Rctd1Epoch {
            mjd_mid: 61312.0 + hrs / 24.0,
            sky_sigma: 1.0,
            p_t: 6.0,
            catalog_digest_prefix: *b"0123456789abcdef",
            detections: dets,
        };
        let (tf, tsha) = arc.save_epoch_transients(&obs_id, &rctd).unwrap();
        let min_tot = (hrs * 60.0).round() as u32;
        manifest.epochs.push(ArchiveEpochEntry {
            obs_id,
            source_uri: format!("https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/r0105402002001002001_{ei:04}_wfi14_f146_cal.asdf"),
            start_time: format!("2026-09-29T{:02}:{:02}:00Z", 20 + min_tot / 60, min_tot % 60),
            mid_time: Some(format!("2026-09-29T{:02}:{:02}:28Z", 20 + min_tot / 60, min_tot % 60)),
            exp_time_s: Some(56.0),
            hours_since_start: hrs,
            filter: Some("F146".into()),
            detector: Some("WFI14".into()),
            conversion_megajanskys: Some(0.215),
            raw_bytes: 1000,
            input_sha256: format!("{ei:064x}"),
            input_etag: None,
            input_version_id: None,
            epoch_file: ef,
            payload_sha256: psha,
            artifact_sha256: asha,
            stamp_file: None,
            stamp_sha256: None,
            transient_file: Some(tf),
            transient_sha256: Some(tsha),
            transient_count: Some(rctd.detections.len()),
            affine: Affine2D::identity(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.05,
            matched_align_stars: 40,
            global_sky_bg: 10.0,
            zeropoint_r25_est: 1.0,
            alignment_accepted: true,
        });
    }
    arc.save_manifest(&mut manifest).unwrap();

    // 1. Offline mover linking
    let (mover_rep, mask) = link_movers_from_archive(&arc, 5, 0.5, 1600.0, true).unwrap();
    assert_eq!(
        mover_rep.tracks.len(),
        1,
        "Must recover exactly 1 synthetic asteroid"
    );
    assert_eq!(mover_rep.tracks[0].matched_frames, 8);
    assert!(dir.join("analysis/movers.json").exists());
    let ades = fs::read_to_string(dir.join("analysis/movers.ades.psv")).unwrap();
    assert!(
        ades.contains("|289|"),
        "ADES PSV must use Roman MPC code 289"
    );

    // 2. Offline stationary new-source transient detection (must exclude mover!)
    let sn_rep = find_new_source_transients(&arc, Some(&mask), 3, true).unwrap();
    assert_eq!(
        sn_rep.transients.len(),
        1,
        "Must find exactly 1 stationary blank-sky supernova and exclude the asteroid"
    );
    assert_eq!(sn_rep.transients[0].discovery_group, "explosion_transient");
    assert_eq!(sn_rep.transients[0].evidence_badge, "NEW_SOURCE_TRANSIENT");
    assert_eq!(sn_rep.transients[0].matched_epochs, 5);

    // 3. Reanalysis triggers SOLAR_SYSTEM_CROSSING veto on star #3 AND preserves 5-mag nova on star #5!
    let cfg = ReanalyzeConfig {
        aperture: ApertureChoice::R25,
        top_candidates: 12,
        ..Default::default()
    };
    let (_sum, packets) = reanalyze_archive(&arc, &cfg).unwrap();
    let p3 = packets
        .iter()
        .find(|p| p.star_id == 3)
        .expect("Star #3 must be in packets");
    assert_eq!(
        p3.vetting_status, "SOLAR_SYSTEM_CROSSING",
        "Asteroid crossing star #3 at peak epoch MUST trigger SOLAR_SYSTEM_CROSSING veto"
    );
    assert_eq!(p3.discovery_group, Some(DiscoveryGroup::SolarSystemMover));

    let p5 = packets
        .iter()
        .find(|p| p.star_id == 5)
        .expect("5-mag nova star #5 MUST survive raised amp_mag <= 15.0 cap!");
    assert_eq!(p5.vetting_status, "PASS");
    assert_eq!(p5.discovery_group, Some(DiscoveryGroup::ExplosionTransient));
    assert_eq!(p5.evidence_badge, Some(EvidenceBadge::EruptiveOutburst));

    // 4. Community inventory v2 must aggregate groupCounts, movers, and transients!
    let receipt = VerificationReceipt {
        schema_version: 1,
        sector_id: "gbtds_f1_wfi14".into(),
        contributor: "tester".into(),
        profile_digest: manifest.profile_digest.clone(),
        catalog_digest: manifest.catalog_digest.clone(),
        snapshot_digest: manifest.snapshot_digest.clone(),
        trust_tier: "verified_community".into(),
        epochs_replayed: 8,
        all_exact_payload_match: true,
        replay_passed: true,
        verified_at: "2026-12-30T16:00:00Z".into(),
    };
    fs::write(
        dir.join("verification.json"),
        serde_json::to_vec_pretty(&receipt).unwrap(),
    )
    .unwrap();
    let inv_path = dir.join("inv.json");
    let inv = build_community_inventory(std::slice::from_ref(&dir), &inv_path).unwrap();
    assert_eq!(inv.schema_version, 2);
    assert_eq!(inv.movers.len(), 1);
    assert_eq!(inv.transients.len(), 1);
    assert_eq!(
        inv.group_counts
            .get("solar_system_mover")
            .copied()
            .unwrap_or(0),
        1
    );
    assert!(
        inv.group_counts
            .get("explosion_transient")
            .copied()
            .unwrap_or(0)
            >= 2,
        "Both nova star #5 and blank-sky new source must be counted in explosion_transient"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn link_visits_flare_periodic_and_tns_cache_work() {
    // 1. FRED flare model -> Group 4
    let n = 80usize;
    let hrs: Vec<f64> = (0..n).map(|i| i as f64 * 0.1).collect();
    let errs = vec![0.005f32; n];
    let valid = vec![true; n];
    let flare_flux: Vec<f32> = hrs
        .iter()
        .map(|&t| {
            let dt = t - 3.0;
            if dt < 0.0 {
                1.0 + (0.08 * (dt / 0.08).exp()) as f32
            } else {
                1.0 + (0.08 * (-dt / 0.9).exp()) as f32
            }
        })
        .collect();
    let fa = analyze_light_curve(&hrs, &flare_flux, &errs, &valid, 1.0, 0.5);
    assert!(fa.flare.is_some(), "FRED stellar flare must be detected");
    let (fg, fb) = classify_7group_signal(&fa, "stellar_flare", "PASS", 0.09, 0.5, 16.0, 0.3, 18.0);
    assert_eq!(fg, DiscoveryGroup::StellarFlare);
    assert_eq!(fb, EvidenceBadge::FredStellarFlare);

    // 2. Sinusoidal pulsating star -> Group 6
    let per_flux: Vec<f32> = hrs
        .iter()
        .map(|&t| 1.0 + 0.04 * (2.0 * std::f64::consts::PI * t / 2.4).sin() as f32)
        .collect();
    let pa = analyze_light_curve(&hrs, &per_flux, &errs, &valid, 1.0, 0.5);
    assert!(
        pa.periodic.is_some(),
        "Periodic pulsating wave must be detected"
    );
    let (pg, pb) = classify_7group_signal(
        &pa,
        "pulsating_variable",
        "PASS",
        0.08,
        8.0,
        8.0,
        0.15,
        25.0,
    );
    assert_eq!(pg, DiscoveryGroup::PulsatingRotatingVariable);
    assert_eq!(pb, EvidenceBadge::PeriodicWave);

    // 3. Cross-visit sky matching (`link_visits_cross_match`)
    let root = make_temp_dir("crossvisit");
    let dir_a = root.join("visit_a");
    let dir_b = root.join("visit_b");
    let arc_a = RomanArchive::open_or_create(&dir_a).unwrap();
    let arc_b = RomanArchive::open_or_create(&dir_b).unwrap();
    let stars_a: Vec<ArchiveStar> = (0..25)
        .map(|id| ArchiveStar {
            id,
            x_ref: 200.0 + (id % 5) as f64 * 400.0,
            y_ref: 200.0 + (id / 5) as f64 * 400.0,
            ra_deg: Some(80.50 + (id % 5) as f64 * 0.01),
            dec_deg: Some(-69.50 + (id / 5) as f64 * 0.01),
            ref_flux_r15: 800.0,
            ref_flux_r25: 1000.0,
            ref_flux_r35: 1100.0,
            ref_snr: 60.0,
            fwhm_px: 1.9,
            sharpness: 0.45,
            roundness: 0.05,
            psf_chi2: 1.0,
            is_extended: false,
        })
        .collect();
    let mut stars_b = stars_a.clone();
    // Inject 1 brand-new bright supernova inside Visit A's sky footprint in Visit B!
    stars_b.push(ArchiveStar {
        id: 25,
        x_ref: 1050.0,
        y_ref: 1050.0,
        ra_deg: Some(80.525),
        dec_deg: Some(-69.475),
        ref_flux_r15: 1600.0,
        ref_flux_r25: 2000.0,
        ref_flux_r35: 2200.0,
        ref_snr: 45.0,
        fwhm_px: 1.9,
        sharpness: 0.45,
        roundness: 0.05,
        psf_chi2: 1.0,
        is_extended: false,
    });
    let cat_a = arc_a.save_catalog(&stars_a).unwrap();
    let cat_b = arc_b.save_catalog(&stars_b).unwrap();
    let prof = ExtractionProfile::default();
    for (arc_v, cat_d, n_st, obs) in [
        (&arc_a, cat_a, stars_a.len(), "visit_a_ep0"),
        (&arc_b, cat_b, stars_b.len(), "visit_b_ep0"),
    ] {
        let mut mv = ArchiveManifest {
            schema_version: ARCHIVE_SCHEMA_VERSION,
            extractor_version: "roman-l2-v4-mjy-rce3".into(),
            profile_digest: prof.digest(),
            extraction_profile: prof.clone(),
            catalog_digest: cat_d,
            snapshot_digest: String::new(),
            filter: Some("F146".into()),
            detector: Some("WFI04".into()),
            ra_v1: Some(80.52),
            dec_v1: Some(-69.48),
            pixel_area_sr: 2.84e-13,
            pixel_scale_arcsec: 0.11,
            stamp_size: 15,
            master_obs_id: obs.into(),
            master_stars_count: n_st,
            total_detected_ref_stars: n_st,
            stamps_archived: false,
            transients_archived: false,
            ref_frame_digest: None,
            raw_bytes_ingested_total: 1000,
            archive_bytes_total: 0,
            compression_ratio: 0.0,
            epochs: Vec::new(),
        };
        arc_v.save_manifest(&mut mv).unwrap();
    }
    let out_cv = root.join("crossvisit.json");
    let cv = link_visits_cross_match(&[dir_a, dir_b], Some(&out_cv)).unwrap();
    assert_eq!(cv.matched_star_pairs, 25);
    assert_eq!(cv.cross_visit_new_sources.len(), 1);
    assert!((cv.cross_visit_new_sources[0].ra_deg - 80.525).abs() < 1e-6);

    // 4. Local TNS CSV cache parsing (decimal + sexagesimal)
    let tns_csv = root.join("tns_public.csv");
    fs::write(
        &tns_csv,
        "name,ra,declination,type,discoverydate,redshift\n\
         SN 2026abc,80.5250,-69.4750,SN Ia,2026-11-25,0.042\n\
         AT 2026xyz,17:54:00.00,-28:42:00.0,Nova,2026-09-29,\n",
    )
    .unwrap();
    let m1 = query_tns_cache(80.52505, -69.47502, 2.0, &tns_csv)
        .unwrap()
        .expect("Should match decimal TNS SN");
    assert_eq!(m1.name, "SN 2026abc");
    assert_eq!(m1.obj_type, "SN Ia");
    let m2 = query_tns_cache(268.5, -28.7, 2.0, &tns_csv)
        .unwrap()
        .expect("Should match sexagesimal TNS Nova");
    assert_eq!(m2.name, "AT 2026xyz");
    let _ = sha256_hex(b"ok");
    let _ = fs::remove_dir_all(&root);
}
