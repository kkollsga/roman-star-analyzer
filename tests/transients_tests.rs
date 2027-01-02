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

    let mut cat_pref = [0u8; 16];
    let cb = cat_digest.as_bytes();
    cat_pref[..cb.len().min(16)].copy_from_slice(&cb[..cb.len().min(16)]);
    let ep_rctd = Rctd1Epoch {
        mjd_mid: 61373.41724537,
        sky_sigma: 1.25,
        p_t: 7.5,
        catalog_digest_prefix: cat_pref,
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
            flags: TRANSIENT_FLAG_BLANK_SKY
                | roman_star_analyzer::transients::TRANSIENT_FLAG_HAS_WCS,
            stamp_9x9: vec![12.5f32; 81],
        }],
    };
    let encoded = encode_rctd1(&ep_rctd);
    let decoded = decode_rctd1(&encoded).unwrap();
    assert_eq!(decoded.detections.len(), 1);
    assert!((decoded.mjd_mid - 61373.41724537).abs() < 1e-6);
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
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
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
            spacecraft_pos_km: None,
            spacecraft_vel_kms: None,
            ephemeris_reference_frame: None,
            ephemeris_time: None,
            ephemeris_type: None,
            median_fwhm_px: None,
            sky_rms: None,
            transient_total_detected: None,
            transient_min_retained_snr: None,
            transient_ref_frames: None,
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
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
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
            flags: TRANSIENT_FLAG_BLANK_SKY
                | roman_star_analyzer::transients::TRANSIENT_FLAG_HAS_WCS,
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
                flags: TRANSIENT_FLAG_BLANK_SKY
                    | roman_star_analyzer::transients::TRANSIENT_FLAG_HAS_WCS,
                stamp_9x9: vec![30.0f32; 81],
            });
        }
        let mut cat_pref = [0u8; 16];
        let cb = manifest.catalog_digest.as_bytes();
        cat_pref[..cb.len().min(16)].copy_from_slice(&cb[..cb.len().min(16)]);
        let min_tot = (hrs * 60.0).round() as u32;
        let mid_iso = format!(
            "2026-09-29T{:02}:{:02}:28Z",
            20 + min_tot / 60,
            min_tot % 60
        );
        let mjd_mid =
            roman_star_analyzer::cutout::parse_iso_seconds(&mid_iso).unwrap() / 86400.0 + 40587.0;
        let rctd = Rctd1Epoch {
            mjd_mid,
            sky_sigma: 1.0,
            p_t: 6.0,
            catalog_digest_prefix: cat_pref,
            detections: dets,
        };
        let (tf, tsha) = arc.save_epoch_transients(&obs_id, &rctd).unwrap();
        manifest.epochs.push(ArchiveEpochEntry {
            obs_id,
            source_uri: format!("https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/r0105402002001002001_{ei:04}_wfi14_f146_cal.asdf"),
            start_time: format!("2026-09-29T{:02}:{:02}:00Z", 20 + min_tot / 60, min_tot % 60),
            mid_time: Some(mid_iso),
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
            spacecraft_pos_km: None,
            spacecraft_vel_kms: None,
            ephemeris_reference_frame: None,
            ephemeris_time: None,
            ephemeris_type: None,
            median_fwhm_px: None,
            sky_rms: None,
            transient_total_detected: None,
            transient_min_retained_snr: None,
            transient_ref_frames: None,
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
        first_verified_at: None,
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
    // 8-epoch stellar nova star #5 is recorded in `discoveries` with LOW confidence (< 16 clean
    // epochs), while the 5-epoch undithered blank-sky `NEW_SOURCE_TRANSIENT` is accurately rated
    // MEDIUM (`MODERATE_TRANSIENT_SUPPORT`) rather than overclaimed as HIGH!
    assert_eq!(
        inv.transients[0].confidence.as_deref(),
        Some("MEDIUM"),
        "5-epoch undithered blank-sky new source must be rated MEDIUM"
    );
    assert_eq!(
        inv.group_counts_medium
            .get("explosion_transient")
            .copied()
            .unwrap_or(0),
        1,
        "5-epoch blank-sky new source must be counted in group_counts_medium[explosion_transient]"
    );
    assert_eq!(
        inv.group_counts
            .get("explosion_transient")
            .copied()
            .unwrap_or(0),
        0,
        "5-epoch undithered new source must not be inflated into HIGH group_counts"
    );
    assert!(
        inv.discoveries.iter().any(|d| d.star_id == 5
            && d.discovery_group.as_deref() == Some("explosion_transient")
            && d.confidence.as_deref() == Some("LOW")),
        "8-epoch nova star #5 must remain preserved in discoveries with LOW confidence until >=16 ep"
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
            master_dia_digest: None,
            ref_diff_bootstrap_obs_ids: None,
            saturated_cores: None,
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

#[test]
fn astra_p0_p1_regressions_bounds_novae_merge_force_export_footprint_wcs_and_stale_invalidation() {
    use roman_star_analyzer::archive::merge_archives;
    use roman_star_analyzer::share::export_contribution_shard_with_options;
    use roman_star_analyzer::transients::{
        clear_bootstrap_frames, load_bootstrap_frames, save_bootstrap_frame, MasterDiaRef,
        RCTD1_MAX_RAW_BYTES, TRANSIENT_FLAG_HAS_WCS,
    };

    let root = make_temp_dir("astra_regs");

    // 1. P1.1: Pre-allocation LZ4 size guard rejects absurd declared uncompressed size without OOM!
    let mut bomb = Vec::new();
    bomb.extend_from_slice(&((RCTD1_MAX_RAW_BYTES as u32) + 1024).to_le_bytes());
    bomb.extend_from_slice(&[0u8; 32]);
    assert!(
        decode_rctd1(&bomb).is_err(),
        "RCTD1 decoder MUST reject oversized LZ4 uncompressed size before allocating"
    );

    // 2. P0.1 + P1.3: MasterDiaRef roundtrip & persistent multi-session bootstrap accumulator
    let boot_dir = root.join("boot_arc");
    fs::create_dir_all(&boot_dir).unwrap();
    let mdia = MasterDiaRef {
        width: 8,
        height: 8,
        master_obs_id: "ep_000".into(),
        catalog_digest: "c".repeat(64),
        clean: vec![42.0f32; 64],
        valid: vec![1u8; 64],
        ref_local_bgs: vec![10.0f32; 2],
        ref_flux_psf: vec![500.0f32; 2],
    };
    mdia.save(&boot_dir).unwrap();
    let mdia_back = MasterDiaRef::load(&boot_dir).unwrap();
    assert_eq!(mdia_back.master_obs_id, "ep_000");
    assert!((mdia_back.clean[0] - 42.0).abs() < 1e-5);
    for slot in 0..5usize {
        save_bootstrap_frame(&boot_dir, slot, 8, 8, &[slot as f32; 64], &[1u8; 64]).unwrap();
    }
    let (bf, bv) = load_bootstrap_frames(&boot_dir, 8, 8);
    assert_eq!(bf.len(), 5);
    assert_eq!(bv.len(), 5);
    clear_bootstrap_frames(&boot_dir);
    assert!(load_bootstrap_frames(&boot_dir, 8, 8).0.is_empty());

    // 3. P1.2 + P0.2 + P1.4 + P1.5 + P1.8:
    //    - High-duty-cycle 5-of-8 5-mag nova outburst (star #5) -> ExplosionTransient / ERUPTIVE_OUTBURST
    //    - Missing-WCS mover -> suppressed from ADES PSV (no fictitious 0.0000000 coords!)
    //    - merge_archives preserves transients/*.rctd1.lz4 and passes validate()
    //    - export_contribution_shard_with_options(force=true) cleanly replaces shard containing transients/
    //    - Removing transient references from manifest invalidates stale movers/new_sources on reanalysis!
    let dir_a = root.join("arc_part1");
    let dir_b = root.join("arc_part2");
    let dir_m = root.join("arc_merged");
    let stars: Vec<ArchiveStar> = (0..30)
        .map(|id| ArchiveStar {
            id,
            x_ref: 100.0 + (id % 6) as f64 * 50.0,
            y_ref: 100.0 + (id / 6) as f64 * 50.0,
            ra_deg: Some(268.5 + (id % 6) as f64 * 0.002),
            dec_deg: Some(-28.7 + (id / 6) as f64 * 0.002),
            ref_flux_r15: 800.0,
            ref_flux_r25: 1000.0,
            ref_flux_r35: 1100.0,
            ref_snr: 80.0,
            fwhm_px: 1.9,
            sharpness: 0.45,
            roundness: 0.05,
            psf_chi2: 1.0,
            is_extended: false,
        })
        .collect();
    let prof = ExtractionProfile::default();
    for (pdir, range) in [(&dir_a, 0..4usize), (&dir_b, 4..8usize)] {
        let arc = RomanArchive::open_or_create(pdir).unwrap();
        let cat_d = arc.save_catalog(&stars).unwrap();
        let mut cat_pref = [0u8; 16];
        cat_pref.copy_from_slice(&cat_d.as_bytes()[..16]);
        let mut man = ArchiveManifest {
            schema_version: ARCHIVE_SCHEMA_VERSION,
            extractor_version: "roman-l2-v4-mjy-rce3".into(),
            profile_digest: prof.digest(),
            extraction_profile: prof.clone(),
            catalog_digest: cat_d,
            snapshot_digest: String::new(),
            filter: Some("F146".into()),
            detector: Some("WFI01".into()),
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
            master_dia_digest: None,
            ref_diff_bootstrap_obs_ids: None,
            saturated_cores: None,
            raw_bytes_ingested_total: 4000,
            archive_bytes_total: 0,
            compression_ratio: 0.0,
            epochs: Vec::new(),
        };
        for ei in range {
            let hrs = ei as f64 * 0.25;
            // Star #5 erupts on 5 out of 8 epochs (ei >= 3 -> 62.5% duty cycle!)
            let recs: Vec<RawStarEpoch> = (0..stars.len())
                .map(|id| {
                    if id == 5 && ei >= 3 {
                        make_quiet_rec(100_000.0)
                    } else {
                        make_quiet_rec(1000.0)
                    }
                })
                .collect();
            let obs_id = format!("ep_{ei:03}");
            let (ef, psha, asha) = arc.save_epoch_records(&obs_id, &recs).unwrap();
            let min_tot = (hrs * 60.0).round() as u32;
            let mid_iso = format!(
                "2026-09-29T{:02}:{:02}:28Z",
                20 + min_tot / 60,
                min_tot % 60
            );
            let mjd_mid = roman_star_analyzer::cutout::parse_iso_seconds(&mid_iso).unwrap()
                / 86400.0
                + 40587.0;
            // WCS-less moving object (no TRANSIENT_FLAG_HAS_WCS, ra/dec = 0.0)
            let rctd = Rctd1Epoch {
                mjd_mid,
                sky_sigma: 1.0,
                p_t: 6.0,
                catalog_digest_prefix: cat_pref,
                detections: vec![Rctd1Detection {
                    x_ref: 400.0 + (hrs * 180.0) as f32,
                    y_ref: 450.0 + (hrs * 30.0) as f32,
                    ra_deg: 0.0,
                    dec_deg: 0.0,
                    flux: 220.0,
                    snr: 19.0,
                    ref_flux: 0.0,
                    peak_conc: 0.30,
                    roundness: 0.02,
                    neg_dipole_ratio: 0.04,
                    nearest_star_sep_px: 25.0,
                    flags: TRANSIENT_FLAG_BLANK_SKY,
                    stamp_9x9: vec![15.0f32; 81],
                }],
            };
            let (tf, tsha) = arc.save_epoch_transients(&obs_id, &rctd).unwrap();
            man.epochs.push(ArchiveEpochEntry {
                obs_id,
                source_uri: format!("https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/r0105402002001002001_{ei:04}_wfi01_f146_cal.asdf"),
                start_time: format!("2026-09-29T{:02}:{:02}:00Z", 20 + min_tot / 60, min_tot % 60),
                mid_time: Some(mid_iso),
                exp_time_s: Some(56.0),
                hours_since_start: hrs,
                filter: Some("F146".into()),
                detector: Some("WFI01".into()),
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
                transient_count: Some(1),
                affine: Affine2D::identity(),
                shift_x: 0.0,
                shift_y: 0.0,
                rotation_arcsec: 0.0,
                align_rms_px: 0.05,
                matched_align_stars: 30,
                global_sky_bg: 10.0,
                zeropoint_r25_est: 1.0,
            spacecraft_pos_km: None,
            spacecraft_vel_kms: None,
            ephemeris_reference_frame: None,
            ephemeris_time: None,
            ephemeris_type: None,
            median_fwhm_px: None,
            sky_rms: None,
            transient_total_detected: None,
            transient_min_retained_snr: None,
            transient_ref_frames: None,
                alignment_accepted: true,
            });
        }
        arc.save_manifest(&mut man).unwrap();
    }

    // P1.4: merge_archives copies transients and produces a valid merged archive!
    merge_archives(&dir_m, &[dir_a, dir_b]).unwrap();
    let merged = RomanArchive::open_existing(&dir_m).unwrap();
    let val_m = merged.validate().unwrap();
    assert!(
        val_m.valid,
        "Merged archive with RCTD1 transients MUST pass validation: {:?}",
        val_m.errors
    );

    // P1.2 + P1.8: High-duty-cycle 5-of-8 nova -> ExplosionTransient, AND WCS-less mover suppressed from ADES!
    let (_sum, pkts) = reanalyze_archive(&merged, &ReanalyzeConfig::default()).unwrap();
    let p5 = pkts
        .iter()
        .find(|p| p.star_id == 5)
        .expect("High-duty-cycle 5-of-8 nova must appear in proof packets");
    assert_eq!(
        p5.discovery_group,
        Some(DiscoveryGroup::ExplosionTransient),
        "5-of-8 5-mag nova MUST classify as ExplosionTransient, not EclipsingBinary!"
    );
    assert_eq!(p5.evidence_badge, Some(EvidenceBadge::EruptiveOutburst));
    let ades_txt = fs::read_to_string(dir_m.join("analysis/movers.ades.psv")).unwrap();
    assert!(
        !ades_txt.contains("0.0000000"),
        "WCS-less track MUST NOT write fictitious (0,0) coordinates to ADES PSV"
    );
    assert!(ades_txt.contains("suppressed from ADES export due to missing WCS"));

    // P1.5: Forced shard export replaces its own previous output containing transients/ + movers.json!
    let shard_out = root.join("exported_shard");
    export_contribution_shard_with_options(
        &dir_m,
        &shard_out,
        "gbtds_f1_wfi01",
        "milky-way-heart",
        "tester",
        Some(10),
        Some(17),
        false,
    )
    .unwrap();
    export_contribution_shard_with_options(
        &dir_m,
        &shard_out,
        "gbtds_f1_wfi01",
        "milky-way-heart",
        "tester",
        Some(10),
        Some(17),
        true,
    )
    .expect("Forced re-export MUST cleanly replace its own shard with transients/ and movers.json");

    // P0.2: Stripping transient refs from manifest changes snapshot_digest AND deletes stale reports!
    let mut man_stripped = merged.load_manifest().unwrap();
    let old_snap = man_stripped.snapshot_digest.clone();
    man_stripped.transients_archived = false;
    for ep in &mut man_stripped.epochs {
        ep.transient_file = None;
        ep.transient_sha256 = None;
        ep.transient_count = None;
    }
    merged.save_manifest(&mut man_stripped).unwrap();
    assert_ne!(
        man_stripped.snapshot_digest, old_snap,
        "Removing transient commitments MUST change ROMAN-SNAPSHOT-V3 digest"
    );
    reanalyze_archive(&merged, &ReanalyzeConfig::default()).unwrap();
    assert!(
        !dir_m.join("analysis/movers.json").exists(),
        "Stale movers.json MUST be removed when transient channel is absent"
    );

    // 4. P1.7: Rotated 12.76° Visit A footprint rejects corner overhang outside rotated chip!
    let rot_a = root.join("rot_a");
    let rot_b = root.join("rot_b");
    let arc_ra = RomanArchive::open_or_create(&rot_a).unwrap();
    let arc_rb = RomanArchive::open_or_create(&rot_b).unwrap();
    let theta = 12.76f64.to_radians();
    let scale = 0.11 / 3600.0; // deg/px
    let ra_c: f64 = 80.6;
    let dec_c: f64 = -69.3;
    let cos_d = dec_c.to_radians().cos();
    let px_to_sky = |x: f64, y: f64| -> (f64, f64) {
        let dx = (x - 2044.0) * scale;
        let dy = (y - 2044.0) * scale;
        let u = dx * theta.cos() - dy * theta.sin();
        let v = dx * theta.sin() + dy * theta.cos();
        (ra_c + u / cos_d, dec_c + v)
    };
    let mut sa = Vec::new();
    for iy in 0..5 {
        for ix in 0..5 {
            let x = 200.0 + ix as f64 * 900.0;
            let y = 200.0 + iy as f64 * 900.0;
            let (ra, dec) = px_to_sky(x, y);
            sa.push(ArchiveStar {
                id: sa.len(),
                x_ref: x,
                y_ref: y,
                ra_deg: Some(ra),
                dec_deg: Some(dec),
                ref_flux_r15: 800.0,
                ref_flux_r25: 1000.0,
                ref_flux_r35: 1100.0,
                ref_snr: 60.0,
                fwhm_px: 1.9,
                sharpness: 0.45,
                roundness: 0.05,
                psf_chi2: 1.0,
                is_extended: false,
            });
        }
    }
    let mut sb = sa.clone();
    // Point OUTSIDE Visit A's rotated detector (`x = 4300, y = 200`) yet INSIDE Visit A's axis-aligned RA/Dec bbox!
    let (ra_out, dec_out) = px_to_sky(4300.0, 200.0);
    sb.push(ArchiveStar {
        id: sb.len(),
        x_ref: 3900.0,
        y_ref: 500.0,
        ra_deg: Some(ra_out),
        dec_deg: Some(dec_out),
        ref_flux_r15: 1500.0,
        ref_flux_r25: 1800.0,
        ref_flux_r35: 2000.0,
        ref_snr: 40.0,
        fwhm_px: 1.9,
        sharpness: 0.45,
        roundness: 0.05,
        psf_chi2: 1.0,
        is_extended: false,
    });
    // Genuine new source strictly INSIDE Visit A's rotated detector (`x = 2044, y = 2044`)
    let (ra_in, dec_in) = px_to_sky(2044.0, 2044.0);
    sb.push(ArchiveStar {
        id: sb.len(),
        x_ref: 2044.0,
        y_ref: 2044.0,
        ra_deg: Some(ra_in),
        dec_deg: Some(dec_in),
        ref_flux_r15: 1500.0,
        ref_flux_r25: 1800.0,
        ref_flux_r35: 2000.0,
        ref_snr: 40.0,
        fwhm_px: 1.9,
        sharpness: 0.45,
        roundness: 0.05,
        psf_chi2: 1.0,
        is_extended: false,
    });
    for (av, cat, obs) in [(&arc_ra, &sa, "ra0"), (&arc_rb, &sb, "rb0")] {
        let cd = av.save_catalog(cat).unwrap();
        let mut mv = ArchiveManifest {
            schema_version: ARCHIVE_SCHEMA_VERSION,
            extractor_version: "roman-l2-v4-mjy-rce3".into(),
            profile_digest: prof.digest(),
            extraction_profile: prof.clone(),
            catalog_digest: cd,
            snapshot_digest: String::new(),
            filter: Some("F146".into()),
            detector: Some("WFI04".into()),
            ra_v1: Some(ra_c),
            dec_v1: Some(dec_c),
            pixel_area_sr: 2.84e-13,
            pixel_scale_arcsec: 0.11,
            stamp_size: 15,
            master_obs_id: obs.into(),
            master_stars_count: cat.len(),
            total_detected_ref_stars: cat.len(),
            stamps_archived: false,
            transients_archived: false,
            ref_frame_digest: None,
            master_dia_digest: None,
            ref_diff_bootstrap_obs_ids: None,
            saturated_cores: None,
            raw_bytes_ingested_total: 1000,
            archive_bytes_total: 0,
            compression_ratio: 0.0,
            epochs: Vec::new(),
        };
        av.save_manifest(&mut mv).unwrap();
    }
    let cv_rot = link_visits_cross_match(&[rot_a, rot_b], None).unwrap();
    assert_eq!(
        cv_rot.cross_visit_new_sources.len(),
        1,
        "Rotated 12.76° footprint must reject the outside-chip corner source and keep ONLY the interior new source!"
    );
    assert!((cv_rot.cross_visit_new_sources[0].ra_deg - ra_in).abs() < 1e-5);

    // 5. Additional Astra P0/P1 regression tests:
    //    a) Undefined RCTD1 flag bits rejected
    let bad_flag_ep = Rctd1Epoch {
        mjd_mid: 61373.5,
        sky_sigma: 1.0,
        p_t: 6.0,
        catalog_digest_prefix: *b"0123456789abcdef",
        detections: vec![Rctd1Detection {
            x_ref: 100.0,
            y_ref: 100.0,
            ra_deg: 0.0,
            dec_deg: 0.0,
            flux: 50.0,
            snr: 10.0,
            ref_flux: 0.0,
            peak_conc: 0.3,
            roundness: 0.0,
            neg_dipole_ratio: 0.0,
            nearest_star_sep_px: 10.0,
            flags: 1 << 15, // undefined flag bit!
            stamp_9x9: Vec::new(),
        }],
    };
    let bad_flag_bytes = encode_rctd1(&bad_flag_ep);
    assert!(
        decode_rctd1(&bad_flag_bytes).is_err(),
        "Undefined RCTD1 flag bits MUST be rejected"
    );

    //    b) NaN pixel in MasterDiaRef & tampered digest rejected
    let nan_dir = root.join("nan_ref");
    fs::create_dir_all(&nan_dir).unwrap();
    let mdia_ok = MasterDiaRef {
        width: 4,
        height: 4,
        master_obs_id: "m0".into(),
        catalog_digest: "d".repeat(64),
        clean: vec![1.0f32; 16],
        valid: vec![1u8; 16],
        ref_local_bgs: vec![1.0f32; 1],
        ref_flux_psf: vec![10.0f32; 1],
    };
    let ok_dig = mdia_ok.save(&nan_dir).unwrap();
    assert!(MasterDiaRef::load_checked(&nan_dir, Some(&ok_dig)).is_ok());
    assert!(
        MasterDiaRef::load_checked(&nan_dir, Some(&"0".repeat(64))).is_err(),
        "Mismatched MasterDiaRef digest MUST be rejected"
    );
    let mdia_nan = MasterDiaRef {
        clean: vec![f32::NAN; 16],
        ..mdia_ok
    };
    mdia_nan.save(&nan_dir).unwrap();
    assert!(
        MasterDiaRef::load(&nan_dir).is_err(),
        "MasterDiaRef with NaN pixels MUST be rejected"
    );

    //    c) Empty / corrupt TNS cache fails closed (Err) instead of returning Ok(None) -> NOVEL!
    let empty_tns = root.join("empty_tns.csv");
    fs::write(&empty_tns, "name,ra,declination,type\n").unwrap();
    assert!(
        query_tns_cache(80.6, -69.3, 2.0, &empty_tns).is_err(),
        "Header-only empty TNS CSV MUST return Err so it never certifies NOVEL_CANDIDATE"
    );
    let bad_tns = root.join("bad_tns.csv");
    fs::write(&bad_tns, "not_a_tns_file\ngarbage\n").unwrap();
    assert!(
        query_tns_cache(80.6, -69.3, 2.0, &bad_tns).is_err(),
        "Invalid TNS CSV MUST return Err"
    );
    let bad_ra_tns = root.join("bad_ra_tns.csv");
    fs::write(&bad_ra_tns, "name,ra,declination,type\nSN,999,0,SN Ia\n").unwrap();
    assert!(
        query_tns_cache(80.6, -69.3, 2.0, &bad_ra_tns).is_err(),
        "Out-of-range RA=999 TNS row MUST return Err"
    );
    let mixed_tns = root.join("mixed_tns.csv");
    fs::write(
        &mixed_tns,
        "name,ra,declination,type\nSN1,10.0,20.0,SN Ia\nSN_BAD,999,0,SN Ia\n",
    )
    .unwrap();
    assert!(
        query_tns_cache(80.6, -69.3, 2.0, &mixed_tns).is_err(),
        "Partially malformed TNS cache MUST NOT certify Ok(None)"
    );
    for (idx, bad_row) in [
        "SN_B1,17:bad:10,-28:42:00,SN Ia",
        "SN_B2,17:99:00,-28:42:00,SN Ia",
        "SN_B3,-01:30:00,-28:42:00,SN Ia",
        "SN_B4,17:30:00,-90:01:00,SN Ia",
    ]
    .iter()
    .enumerate()
    {
        let p = root.join(format!("bad_sexag_{idx}.csv"));
        fs::write(
            &p,
            format!("name,ra,declination,type\nSN_OK,10.0,20.0,SN Ia\n{bad_row}\n"),
        )
        .unwrap();
        assert!(
            query_tns_cache(80.6, -69.3, 2.0, &p).is_err(),
            "Malformed sexagesimal TNS row `{bad_row}` MUST fail closed"
        );
    }

    //    c2) 4-point mover inside an 8-epoch archive MUST be rejected even when min_frames=4 is passed!
    //        And no-WCS stationary cluster MUST set has_wcs=false!
    let four_dir = root.join("four_pt_8ep");
    let four_arc = RomanArchive::open_or_create(&four_dir).unwrap();
    let cd_f = four_arc.save_catalog(&stars).unwrap();
    let mut cp_f = [0u8; 16];
    cp_f.copy_from_slice(&cd_f.as_bytes()[..16]);
    let mut man_f = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: "roman-l2-v4-mjy-rce3".into(),
        profile_digest: prof.digest(),
        extraction_profile: prof.clone(),
        catalog_digest: cd_f.clone(),
        snapshot_digest: String::new(),
        filter: Some("F146".into()),
        detector: Some("WFI01".into()),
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
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
        raw_bytes_ingested_total: 8000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };
    for ei in 0..8usize {
        let obs_id = format!("ep_{ei:03}");
        let recs: Vec<RawStarEpoch> = (0..stars.len()).map(|_| make_quiet_rec(1000.0)).collect();
        let (ef, psha, asha) = four_arc.save_epoch_records(&obs_id, &recs).unwrap();
        let mut dets = Vec::new();
        // 4-point mover on epochs 0..4 only (must NOT form a track since MIN_MOVER_LINK_EPOCHS == 5!)
        if ei < 4 {
            dets.push(Rctd1Detection {
                x_ref: 400.0 + ei as f32 * 40.0,
                y_ref: 400.0 + ei as f32 * 10.0,
                ra_deg: 268.5,
                dec_deg: -28.7,
                flux: 200.0,
                snr: 18.0,
                ref_flux: 0.0,
                peak_conc: 0.3,
                roundness: 0.02,
                neg_dipole_ratio: 0.04,
                nearest_star_sep_px: 20.0,
                flags: TRANSIENT_FLAG_BLANK_SKY | TRANSIENT_FLAG_HAS_WCS,
                stamp_9x9: Vec::new(),
            });
        }
        // 4-epoch stationary no-WCS transient on epochs 4..8 (must report has_wcs == false!)
        if ei >= 4 {
            dets.push(Rctd1Detection {
                x_ref: 1200.0,
                y_ref: 1200.0,
                ra_deg: 0.0,
                dec_deg: 0.0,
                flux: 250.0,
                snr: 16.0,
                ref_flux: 0.0,
                peak_conc: 0.3,
                roundness: 0.02,
                neg_dipole_ratio: 0.04,
                nearest_star_sep_px: 30.0,
                flags: TRANSIENT_FLAG_BLANK_SKY,
                stamp_9x9: vec![20.0f32; 81],
            });
        }
        let min_tot = (ei * 15) as u32;
        let mid_iso = format!(
            "2026-09-29T{:02}:{:02}:28Z",
            20 + min_tot / 60,
            min_tot % 60
        );
        let mjd_mid =
            roman_star_analyzer::cutout::parse_iso_seconds(&mid_iso).unwrap() / 86400.0 + 40587.0;
        let rctd = Rctd1Epoch {
            mjd_mid,
            sky_sigma: 1.0,
            p_t: 6.0,
            catalog_digest_prefix: cp_f,
            detections: dets,
        };
        let (tf, tsha) = four_arc.save_epoch_transients(&obs_id, &rctd).unwrap();
        man_f.epochs.push(ArchiveEpochEntry {
            obs_id,
            source_uri: format!("https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/r0105402002001002001_{ei:04}_wfi01_f146_cal.asdf"),
            start_time: format!("2026-09-29T{:02}:{:02}:00Z", 20 + min_tot / 60, min_tot % 60),
            mid_time: Some(mid_iso),
            exp_time_s: Some(56.0),
            hours_since_start: ei as f64 * 0.25,
            filter: Some("F146".into()),
            detector: Some("WFI01".into()),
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
            matched_align_stars: 30,
            global_sky_bg: 10.0,
            zeropoint_r25_est: 1.0,
            spacecraft_pos_km: None,
            spacecraft_vel_kms: None,
            ephemeris_reference_frame: None,
            ephemeris_time: None,
            ephemeris_type: None,
            median_fwhm_px: None,
            sky_rms: None,
            transient_total_detected: None,
            transient_min_retained_snr: None,
            transient_ref_frames: None,
            alignment_accepted: true,
        });
    }
    four_arc.save_manifest(&mut man_f).unwrap();
    let (rep4, _) = link_movers_from_archive(&four_arc, 4, 0.5, 1600.0, false).unwrap();
    assert!(
        rep4.tracks.is_empty(),
        "4-point mover MUST NOT be emitted even when min_frames=4 is requested"
    );
    let sn4 = find_new_source_transients(&four_arc, None, 3, false).unwrap();
    assert_eq!(sn4.transients.len(), 1);
    assert!(
        !sn4.transients[0].has_wcs,
        "No-WCS stationary cluster MUST set has_wcs=false so it never queries TNS at (0,0)"
    );

    //    d) Four transient epochs (< MIN_MOVER_LINK_EPOCHS=5) MUST invalidate stale movers.json!
    let stale_dir = root.join("stale_4ep");
    let stale_arc = RomanArchive::open_or_create(&stale_dir).unwrap();
    let cd_s = stale_arc.save_catalog(&stars).unwrap();
    let mut man_s = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: "roman-l2-v4-mjy-rce3".into(),
        profile_digest: prof.digest(),
        extraction_profile: prof.clone(),
        catalog_digest: cd_s.clone(),
        snapshot_digest: String::new(),
        filter: Some("F146".into()),
        detector: Some("WFI01".into()),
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
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
        raw_bytes_ingested_total: 4000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };
    let mut cp_s = [0u8; 16];
    cp_s.copy_from_slice(&cd_s.as_bytes()[..16]);
    for ei in 0..4usize {
        let obs_id = format!("ep_{ei:03}");
        let recs: Vec<RawStarEpoch> = (0..stars.len()).map(|_| make_quiet_rec(1000.0)).collect();
        let (ef, psha, asha) = stale_arc.save_epoch_records(&obs_id, &recs).unwrap();
        let rctd = Rctd1Epoch {
            mjd_mid: 61312.8336574 + ei as f64 / 96.0,
            sky_sigma: 1.0,
            p_t: 6.0,
            catalog_digest_prefix: cp_s,
            detections: Vec::new(),
        };
        let (tf, tsha) = stale_arc.save_epoch_transients(&obs_id, &rctd).unwrap();
        man_s.epochs.push(ArchiveEpochEntry {
            obs_id,
            source_uri: format!("https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/r0105402002001002001_{ei:04}_wfi01_f146_cal.asdf"),
            start_time: format!("2026-09-29T20:{:02}:00Z", ei * 15),
            mid_time: Some(format!("2026-09-29T20:{:02}:28Z", ei * 15)),
            exp_time_s: Some(56.0),
            hours_since_start: ei as f64 * 0.25,
            filter: Some("F146".into()),
            detector: Some("WFI01".into()),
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
            transient_count: Some(0),
            affine: Affine2D::identity(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.05,
            matched_align_stars: 30,
            global_sky_bg: 10.0,
            zeropoint_r25_est: 1.0,
            spacecraft_pos_km: None,
            spacecraft_vel_kms: None,
            ephemeris_reference_frame: None,
            ephemeris_time: None,
            ephemeris_type: None,
            median_fwhm_px: None,
            sky_rms: None,
            transient_total_detected: None,
            transient_min_retained_snr: None,
            transient_ref_frames: None,
            alignment_accepted: true,
        });
    }
    stale_arc.save_manifest(&mut man_s).unwrap();
    fs::create_dir_all(stale_arc.analysis_dir()).unwrap();
    fs::write(stale_arc.analysis_dir().join("movers.json"), b"{}").unwrap();
    let _ = link_movers_from_archive(&stale_arc, 5, 0.5, 1600.0, true).unwrap();
    assert!(
        !stale_arc.analysis_dir().join("movers.json").exists(),
        "4 transient epochs (< 5) MUST remove stale movers.json"
    );
    let _ = TRANSIENT_FLAG_HAS_WCS;

    // 14. Column-spike artifact veto on 9x9 transient stamps (reproducing gbtds_f1_wfi12 vertical spike)
    //     MUST reject 1-px vertical spikes while preserving round Gaussian point-source supernovae!
    let mut v_spike = vec![0.3f32; 81];
    for r in 0..9 {
        v_spike[r * 9 + 4] = match r {
            4 => 75.6,
            5 => 48.2,
            3 => 24.1,
            6 => 15.7,
            2 => 8.5,
            _ => 4.5,
        };
    }
    v_spike[4 * 9 + 3] = 8.2;
    v_spike[4 * 9 + 5] = -2.7;
    assert!(
        roman_star_analyzer::transients::stamp_is_column_or_spike_artifact(&v_spike),
        "1-pixel vertical column/diffraction spike MUST be rejected!"
    );
    let mut round_sn = vec![0.0f32; 81];
    for r in 0..9 {
        for c in 0..9 {
            let d2 = ((r as f32 - 4.0).powi(2) + (c as f32 - 4.0).powi(2)) / (2.0 * 0.95 * 0.95);
            round_sn[r * 9 + c] = 80.0 * (-d2).exp();
        }
    }
    assert!(
        !roman_star_analyzer::transients::stamp_is_column_or_spike_artifact(&round_sn),
        "Round point-source supernova PSF MUST pass!"
    );
    let (reg_mba, thr_mba) =
        roman_star_analyzer::transients::classify_mover_regime_and_threat(28.0);
    assert!(reg_mba.contains("Main-Belt"));
    assert!(
        thr_mba.contains("Unassessed"),
        "Rate-only mover must remain neutral Unassessed until orbit exists, got {thr_mba}"
    );
    let (reg_neo, thr_neo) =
        roman_star_analyzer::transients::classify_mover_regime_and_threat(180.0);
    assert!(reg_neo.contains("NEO"));
    assert!(thr_neo.contains("Watch"));

    // 15. Detector-border bypass regression: synthetic full-WFI track at x=20, y=100..220
    //     (all coords < 512) MUST STILL be rejected by the 28-px border guard!
    let border_dir = root.join("border_mover_arc");
    let border_arc = RomanArchive::open_or_create(&border_dir).unwrap();
    let mut b_stars = Vec::new();
    for id in 0..8 {
        b_stars.push(ArchiveStar {
            id,
            x_ref: 200.0 + id as f64 * 20.0,
            y_ref: 200.0,
            ra_deg: Some(268.5 + id as f64 * 0.001),
            dec_deg: Some(-28.6),
            ref_flux_r15: 900.0,
            ref_flux_r25: 1000.0,
            ref_flux_r35: 1050.0,
            ref_snr: 120.0,
            fwhm_px: 1.9,
            sharpness: 0.72,
            roundness: 0.01,
            psf_chi2: 1.0,
            is_extended: false,
        });
    }
    let b_cat = border_arc.save_catalog(&b_stars).unwrap();
    let mut b_cp = [0u8; 16];
    let b_cb = b_cat.as_bytes();
    b_cp[..b_cb.len().min(16)].copy_from_slice(&b_cb[..b_cb.len().min(16)]);
    let b_prof = ExtractionProfile::default();
    let mut b_man = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: env!("CARGO_PKG_VERSION").into(),
        profile_digest: b_prof.digest(),
        extraction_profile: b_prof,
        catalog_digest: b_cat,
        snapshot_digest: String::new(),
        filter: Some("F146".into()),
        detector: Some("WFI01".into()),
        ra_v1: Some(268.5),
        dec_v1: Some(-28.6),
        pixel_scale_arcsec: 0.11,
        pixel_area_sr: 2.84e-13,
        stamp_size: 15,
        master_obs_id: "r0105402002001002001_0001_wfi01_f146_cal".into(),
        master_stars_count: b_stars.len(),
        total_detected_ref_stars: b_stars.len(),
        stamps_archived: false,
        transients_archived: true,
        ref_frame_digest: None,
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
        raw_bytes_ingested_total: 6000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };
    for ei in 0..6usize {
        let obs_id = format!("r0105402002001002001_{ei:04}_wfi01_f146_cal");
        let mid_str = format!("2026-09-29T20:{:02}:28Z", ei * 10);
        let mjd_mid =
            roman_star_analyzer::cutout::parse_iso_seconds(&mid_str).unwrap() / 86400.0 + 40587.0;
        let recs = vec![RawStarEpoch::default(); b_stars.len()];
        let (ef, psha, asha) = border_arc.save_epoch_records(&obs_id, &recs).unwrap();
        let rctd = Rctd1Epoch {
            mjd_mid,
            sky_sigma: 1.0,
            p_t: 6.0,
            catalog_digest_prefix: b_cp,
            detections: vec![Rctd1Detection {
                x_ref: 20.0,
                y_ref: 100.0 + ei as f32 * 24.0,
                ra_deg: 268.5,
                dec_deg: -28.6 + ei as f64 * 0.0007,
                flux: 200.0,
                snr: 14.0,
                ref_flux: 0.0,
                peak_conc: 0.4,
                roundness: 0.0,
                neg_dipole_ratio: 0.02,
                nearest_star_sep_px: 15.0,
                flags: TRANSIENT_FLAG_BLANK_SKY | TRANSIENT_FLAG_HAS_WCS,
                stamp_9x9: Vec::new(),
            }],
        };
        let (tf, tsha) = border_arc.save_epoch_transients(&obs_id, &rctd).unwrap();
        b_man.epochs.push(ArchiveEpochEntry {
            obs_id,
            source_uri: format!("https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/r0105402002001002001_{ei:04}_wfi01_f146_cal.asdf"),
            start_time: format!("2026-09-29T20:{:02}:00Z", ei * 10),
            mid_time: Some(mid_str),
            exp_time_s: Some(56.0),
            hours_since_start: ei as f64 * 0.5,
            filter: Some("F146".into()),
            detector: Some("WFI01".into()),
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
            transient_count: Some(1),
            affine: Affine2D::identity(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.05,
            matched_align_stars: 30,
            global_sky_bg: 10.0,
            zeropoint_r25_est: 1.0,
            spacecraft_pos_km: None,
            spacecraft_vel_kms: None,
            ephemeris_reference_frame: None,
            ephemeris_time: None,
            ephemeris_type: None,
            median_fwhm_px: None,
            sky_rms: None,
            transient_total_detected: None,
            transient_min_retained_snr: None,
            transient_ref_frames: None,
            alignment_accepted: true,
        });
    }
    border_arc.save_manifest(&mut b_man).unwrap();
    let (b_rep, _) = link_movers_from_archive(&border_arc, 5, 0.5, 1600.0, false).unwrap();
    assert!(
        b_rep.tracks.is_empty(),
        "Border track at x=20 (all coords < 512) MUST be rejected by WFI border guard!"
    );

    // Regression: `refDiffBootstrapObsIds` structural validation in `RomanArchive::validate()`
    let mut valid_boot = vec![b_man.master_obs_id.clone()];
    for ep in &b_man.epochs {
        if ep.obs_id != b_man.master_obs_id && valid_boot.len() < 5 {
            valid_boot.push(ep.obs_id.clone());
        }
    }
    b_man.ref_diff_bootstrap_obs_ids = Some(valid_boot.clone());
    border_arc.save_manifest(&mut b_man).unwrap();
    let v_ok = border_arc.validate().unwrap();
    assert!(
        v_ok.valid,
        "Valid 5-entry refDiffBootstrapObsIds starting with masterObsId must validate: {:?}",
        v_ok.errors
    );

    // Wrong length (4 instead of 5) must fail validation
    b_man.ref_diff_bootstrap_obs_ids = Some(valid_boot[..4].to_vec());
    border_arc.save_manifest(&mut b_man).unwrap();
    assert!(
        !border_arc.validate().unwrap().valid,
        "4-entry refDiffBootstrapObsIds must fail validation"
    );

    // Duplicate entry must fail validation
    let mut dup_boot = valid_boot.clone();
    dup_boot[4] = dup_boot[1].clone();
    b_man.ref_diff_bootstrap_obs_ids = Some(dup_boot);
    border_arc.save_manifest(&mut b_man).unwrap();
    assert!(
        !border_arc.validate().unwrap().valid,
        "Duplicate refDiffBootstrapObsIds must fail validation"
    );

    // Wrong master at index 0 must fail validation
    let mut bad_master = valid_boot.clone();
    bad_master.swap(0, 1);
    b_man.ref_diff_bootstrap_obs_ids = Some(bad_master);
    border_arc.save_manifest(&mut b_man).unwrap();
    assert!(
        !border_arc.validate().unwrap().valid,
        "refDiffBootstrapObsIds[0] != masterObsId must fail validation"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn zero_rescan_det_recurrence_stamp_negref_and_cross_detector_mover_coalescing() {
    use roman_star_analyzer::transients::TRANSIENT_FLAG_HAS_WCS;
    let root = std::env::temp_dir().join(format!("roman_zero_rescan_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let d1 = root.join("gbtds_f1_wfi10").join("tester");
    let d2 = root.join("gbtds_f1_wfi01").join("tester");
    let arc1 = RomanArchive::open_or_create(&d1).unwrap();
    let arc2 = RomanArchive::open_or_create(&d2).unwrap();

    let stars: Vec<ArchiveStar> = (0..12usize)
        .map(|i| ArchiveStar {
            id: i,
            x_ref: 200.0 + i as f64 * 150.0,
            y_ref: 200.0 + i as f64 * 100.0,
            ra_deg: Some(268.4 + i as f64 * 0.002),
            dec_deg: Some(-28.66 + i as f64 * 0.001),
            ref_flux_r15: 900.0,
            ref_flux_r25: 1000.0,
            ref_flux_r35: 1050.0,
            ref_snr: 80.0,
            fwhm_px: 1.9,
            sharpness: 0.65,
            roundness: 0.02,
            psf_chi2: 1.0,
            is_extended: false,
        })
        .collect();
    let prof = ExtractionProfile::default();
    let mut round_stamp = vec![0.0f32; 81];
    for r in 0..9 {
        for c in 0..9 {
            let d2 = ((r as f32 - 4.0).powi(2) + (c as f32 - 4.0).powi(2)) / (2.0 * 0.9 * 0.9);
            round_stamp[r * 9 + c] = 50.0 * (-d2).exp();
        }
    }
    let mut dipole_stamp = round_stamp.clone();
    dipole_stamp[4 * 9 + 5] = -35.0; // -0.70 * center -> negative dipole artifact

    // Build d1 (WFI10, epochs 0..6, t=0..1.25h) with:
    //  - Real fast asteroid segment 1 (69.6"/hr East, +5.6"/hr North)
    //  - Bogus detector-fixed hot pixel at detector (2500, 2500) that drifts in ref coords with dither
    //    (must be rejected as BOTH mover AND stationary new source!)
    //  - Bogus stamp-less stationary source at (1400, 1400) (must be rejected!)
    //  - Bogus negative-ref stationary source at (1600, 1600, ref_flux=-2.5) (must be rejected!)
    //  - Bogus negative-dipole-stamp stationary source at (1800, 1800) (must be rejected!)
    //  - Genuine sky-fixed stationary transient at (1200, 1200) across distinct dithers with round stamp!
    let ra0 = 268.400000f64;
    let dec0 = -28.668000f64;
    let cos_dec = dec0.to_radians().cos();
    let vx_sky = 69.6f64; // arcsec/hr
    let vy_sky = 5.6f64; // arcsec/hr

    let build_chip = |arc: &RomanArchive,
                      dir: &PathBuf,
                      sec: &str,
                      det: &str,
                      t_offset_hr: f64,
                      include_artifacts: bool| {
        let cd = arc.save_catalog(&stars).unwrap();
        let mut man = ArchiveManifest {
            schema_version: ARCHIVE_SCHEMA_VERSION,
            extractor_version: "roman-l2-v4-mjy-rce3".into(),
            profile_digest: prof.digest(),
            extraction_profile: prof.clone(),
            catalog_digest: cd.clone(),
            snapshot_digest: String::new(),
            filter: Some("F146".into()),
            detector: Some(det.into()),
            ra_v1: Some(ra0),
            dec_v1: Some(dec0),
            pixel_scale_arcsec: 0.11,
            pixel_area_sr: 2.843e-13,
            stamp_size: 15,
            master_obs_id: format!("r0105402002001002001_0000_{}_f146_cal", det.to_lowercase()),
            master_stars_count: stars.len(),
            total_detected_ref_stars: stars.len(),
            stamps_archived: false,
            transients_archived: true,
            ref_frame_digest: None,
            master_dia_digest: None,
            ref_diff_bootstrap_obs_ids: None,
            saturated_cores: None,
            raw_bytes_ingested_total: 6000,
            archive_bytes_total: 0,
            compression_ratio: 10.0,
            epochs: Vec::new(),
        };
        let mut cp = [0u8; 16];
        cp[..16].copy_from_slice(&cd.as_bytes()[..16]);

        for ei in 0..6usize {
            let t_hr = t_offset_hr + ei as f64 * 0.25;
            // Dither pattern that repeats at ei=0,3 and shifts by (5, 4) px on others
            let dx_dith = ((ei % 3) as f64) * 5.0;
            let dy_dith = ((ei % 3) as f64) * 4.0;
            let aff = Affine2D {
                a0: dx_dith,
                a1: 1.0,
                a2: 0.0,
                b0: dy_dith,
                b1: 0.0,
                b2: 1.0,
            };
            let obs_id = format!(
                "r0105402002001002001_{:04}_{}_f146_cal",
                ei,
                det.to_lowercase()
            );
            let recs: Vec<RawStarEpoch> = stars.iter().map(|_| make_quiet_rec(1000.0)).collect();
            let (ef, psha, asha) = arc.save_epoch_records(&obs_id, &recs).unwrap();

            // Genuine moving asteroid point
            let ra_ast = ra0 + (vx_sky * t_hr) / (3600.0 * cos_dec);
            let dec_ast = dec0 + (vy_sky * t_hr) / 3600.0;
            let x_ast = 500.0 + (ei as f64) * 155.0;
            let y_ast = 500.0 + (ei as f64) * 12.0;
            let mut dets = vec![Rctd1Detection {
                x_ref: x_ast as f32,
                y_ref: y_ast as f32,
                ra_deg: ra_ast,
                dec_deg: dec_ast,
                flux: 220.0,
                snr: 14.0,
                ref_flux: -1.5, // slightly negative Bulge sky background must NOT kill real movers!
                peak_conc: 0.30,
                roundness: 0.03,
                neg_dipole_ratio: 0.05,
                nearest_star_sep_px: 20.0,
                flags: TRANSIENT_FLAG_BLANK_SKY | TRANSIENT_FLAG_HAS_WCS,
                stamp_9x9: round_stamp.clone(),
            }];

            if include_artifacts {
                // 1) Detector-fixed bad pixel at detector (2500, 2500) -> moves with -dither in ref!
                dets.push(Rctd1Detection {
                    x_ref: (2500.0 - dx_dith) as f32,
                    y_ref: (2500.0 - dy_dith) as f32,
                    ra_deg: ra0 + 0.01,
                    dec_deg: dec0 + 0.01,
                    flux: 180.0,
                    snr: 20.0,
                    ref_flux: 0.1,
                    peak_conc: 0.3,
                    roundness: 0.02,
                    neg_dipole_ratio: 0.05,
                    nearest_star_sep_px: 20.0,
                    flags: TRANSIENT_FLAG_BLANK_SKY | TRANSIENT_FLAG_HAS_WCS,
                    stamp_9x9: round_stamp.clone(),
                });
                // 2) Stamp-less stationary source (must be rejected by required-stamp gate!)
                dets.push(Rctd1Detection {
                    x_ref: 1400.0,
                    y_ref: 1400.0,
                    ra_deg: ra0 + 0.02,
                    dec_deg: dec0 + 0.02,
                    flux: 150.0,
                    snr: 12.0,
                    ref_flux: 0.1,
                    peak_conc: 0.3,
                    roundness: 0.02,
                    neg_dipole_ratio: 0.05,
                    nearest_star_sep_px: 20.0,
                    flags: TRANSIENT_FLAG_BLANK_SKY | TRANSIENT_FLAG_HAS_WCS,
                    stamp_9x9: Vec::new(),
                });
                // 3) Negative reference defect stationary source (ref_flux = -2.5 -> rejected!)
                dets.push(Rctd1Detection {
                    x_ref: 1600.0,
                    y_ref: 1600.0,
                    ra_deg: ra0 + 0.03,
                    dec_deg: dec0 + 0.03,
                    flux: 150.0,
                    snr: 12.0,
                    ref_flux: -2.5,
                    peak_conc: 0.3,
                    roundness: 0.02,
                    neg_dipole_ratio: 0.05,
                    nearest_star_sep_px: 20.0,
                    flags: TRANSIENT_FLAG_BLANK_SKY | TRANSIENT_FLAG_HAS_WCS,
                    stamp_9x9: round_stamp.clone(),
                });
                // 4) Compact negative-dipole stamp stationary source (rejected!)
                dets.push(Rctd1Detection {
                    x_ref: 1800.0,
                    y_ref: 1800.0,
                    ra_deg: ra0 + 0.04,
                    dec_deg: dec0 + 0.04,
                    flux: 150.0,
                    snr: 12.0,
                    ref_flux: 0.1,
                    peak_conc: 0.3,
                    roundness: 0.02,
                    neg_dipole_ratio: 0.05,
                    nearest_star_sep_px: 20.0,
                    flags: TRANSIENT_FLAG_BLANK_SKY | TRANSIENT_FLAG_HAS_WCS,
                    stamp_9x9: dipole_stamp.clone(),
                });
                // 5) Genuine sky-fixed stationary transient across distinct dithers with round stamp
                if (1..=4).contains(&ei) {
                    dets.push(Rctd1Detection {
                        x_ref: 1200.0,
                        y_ref: 1200.0,
                        ra_deg: ra0 + 0.05,
                        dec_deg: dec0 + 0.05,
                        flux: 200.0,
                        snr: 15.0,
                        ref_flux: 0.1,
                        peak_conc: 0.3,
                        roundness: 0.02,
                        neg_dipole_ratio: 0.05,
                        nearest_star_sep_px: 25.0,
                        flags: TRANSIENT_FLAG_BLANK_SKY | TRANSIENT_FLAG_HAS_WCS,
                        stamp_9x9: round_stamp.clone(),
                    });
                }
            }

            let tot_min = (t_hr * 60.0).round() as u32;
            let mid_iso = format!(
                "2026-09-29T{:02}:{:02}:28Z",
                18 + tot_min / 60,
                tot_min % 60
            );
            let mjd_mid = roman_star_analyzer::cutout::parse_iso_seconds(&mid_iso).unwrap()
                / 86400.0
                + 40587.0;
            let rctd = Rctd1Epoch {
                mjd_mid,
                sky_sigma: 1.0,
                p_t: 6.0,
                catalog_digest_prefix: cp,
                detections: dets,
            };
            let (tf, tsha) = arc.save_epoch_transients(&obs_id, &rctd).unwrap();
            man.epochs.push(ArchiveEpochEntry {
                obs_id,
                source_uri: format!(
                    "https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/r0105402002001002001_{:04}_{}_f146_cal.asdf",
                    ei,
                    det.to_lowercase()
                ),
                start_time: format!(
                    "2026-09-29T{:02}:{:02}:00Z",
                    18 + tot_min / 60,
                    tot_min % 60
                ),
                mid_time: Some(mid_iso),
                exp_time_s: Some(56.0),
                hours_since_start: ei as f64 * 0.25,
                filter: Some("F146".into()),
                detector: Some(det.into()),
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
                affine: aff,
                shift_x: dx_dith,
                shift_y: dy_dith,
                rotation_arcsec: 0.0,
                align_rms_px: 0.05,
                matched_align_stars: 30,
                global_sky_bg: 10.0,
                zeropoint_r25_est: 1.0,
            spacecraft_pos_km: None,
            spacecraft_vel_kms: None,
            ephemeris_reference_frame: None,
            ephemeris_time: None,
            ephemeris_type: None,
            median_fwhm_px: None,
            sky_rms: None,
            transient_total_detected: None,
            transient_min_retained_snr: None,
            transient_ref_frames: None,
                alignment_accepted: true,
            });
        }
        arc.save_manifest(&mut man).unwrap();
        let meta = serde_json::json!({
            "schemaVersion": 1,
            "sectorId": sec,
            "regionId": "milky-way-heart",
            "tileGx": 10,
            "tileGy": 17,
            "contributor": "tester",
            "exportedDateUtc": "2026-12-31",
            "profileVersion": prof.algorithm_version,
            "profileDigest": man.profile_digest,
            "catalogDigest": man.catalog_digest,
            "snapshotDigest": man.snapshot_digest,
            "filter": "F146",
            "detector": det,
            "epochsCount": 6,
            "masterStarsCount": stars.len(),
            "timeSpanHours": 1.25,
            "claimsPlanetCandidate": false,
            "totalBytes": 10000
        });
        fs::write(
            dir.join("contribution.json"),
            serde_json::to_vec_pretty(&meta).unwrap(),
        )
        .unwrap();
        let receipt = VerificationReceipt {
            schema_version: 1,
            sector_id: sec.into(),
            contributor: "tester".into(),
            profile_digest: man.profile_digest.clone(),
            catalog_digest: man.catalog_digest.clone(),
            snapshot_digest: man.snapshot_digest.clone(),
            trust_tier: "verified_community".into(),
            epochs_replayed: 6,
            all_exact_payload_match: true,
            replay_passed: true,
            first_verified_at: None,
            verified_at: "2026-12-31T10:00:00Z".into(),
        };
        fs::write(
            dir.join("verification.json"),
            serde_json::to_vec_pretty(&receipt).unwrap(),
        )
        .unwrap();
    };

    build_chip(&arc1, &d1, "gbtds_f1_wfi10", "WFI10", 0.0, true);
    build_chip(&arc2, &d2, "gbtds_f1_wfi01", "WFI01", 2.75, false); // 1.5h gap after t=1.25h!

    let (m1, mask1) = link_movers_from_archive(&arc1, 5, 0.5, 1600.0, true).unwrap();
    assert_eq!(
        m1.tracks.len(),
        1,
        "Must keep real asteroid and drop detector-fixed artifacts"
    );
    assert_eq!(m1.tracks[0].matched_frames, 6);

    let ns1 = find_new_source_transients(&arc1, Some(&mask1), 3, true).unwrap();
    assert_eq!(
        ns1.transients.len(),
        1,
        "Must keep ONLY the genuine sky-fixed round-stamp transient and drop bad-pixel/stampless/neg-ref/dipole artifacts"
    );
    assert!((ns1.transients[0].x_ref - 1200.0).abs() < 0.5);

    let inv_path = root.join("inv.json");
    let inv = build_community_inventory(std::slice::from_ref(&root), &inv_path).unwrap();
    assert_eq!(
        inv.movers.len(),
        1,
        "Cross-detector asteroid WFI10 -> WFI01 must coalesce into 1 single InventoryMover!"
    );
    assert_eq!(inv.movers[0].detections, 12);
    assert_eq!(
        inv.movers[0].linked_sectors,
        vec!["gbtds_f1_wfi10", "gbtds_f1_wfi01"]
    );
    assert_eq!(
        inv.group_counts
            .get("solar_system_mover")
            .copied()
            .unwrap_or(0),
        1
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cross_visit_wcs_shift_saturated_core_guard_and_host_embedded_supernova() {
    use roman_star_analyzer::archive::SaturatedCoreFootprint;

    let root = make_temp_dir("crossvisit_sn_host");
    let dir_a = root.join("ngc6811_v03");
    let dir_b = root.join("ngc6811_v04");
    let arc_a = RomanArchive::open_or_create(&dir_a).unwrap();
    let arc_b = RomanArchive::open_or_create(&dir_b).unwrap();

    // 30 steady calibration stars + 1 extended host galaxy (id=30, AT2026amqr analogue!)
    let dec0 = 46.20_f64;
    let ra0 = 294.50_f64;
    let cosd = dec0.to_radians().cos();
    let scale_deg_px = 0.11 / 3600.0;

    let mut cat_a = Vec::new();
    let mut cat_b = Vec::new();

    // Constant +0.65" RA, -0.45" Dec commissioning WCS offset in Visit B!
    let wcs_off_ra_deg = (0.65 / 3600.0) / cosd;
    let wcs_off_dec_deg = -0.45 / 3600.0;

    for id in 0..30usize {
        let x = 400.0 + (id % 6) as f64 * 550.0;
        let y = 400.0 + (id / 6) as f64 * 600.0;
        let ra = ra0 + (x - 2044.0) * scale_deg_px / cosd;
        let dec = dec0 + (y - 2044.0) * scale_deg_px;
        cat_a.push(ArchiveStar {
            id,
            x_ref: x,
            y_ref: y,
            ra_deg: Some(ra),
            dec_deg: Some(dec),
            ref_flux_r15: 800.0,
            ref_flux_r25: 1000.0,
            ref_flux_r35: 1050.0,
            ref_snr: 120.0,
            fwhm_px: 2.0,
            sharpness: 0.72,
            roundness: 0.02,
            psf_chi2: 1.0,
            is_extended: false,
        });
        cat_b.push(ArchiveStar {
            id,
            x_ref: x,
            y_ref: y,
            ra_deg: Some(ra + wcs_off_ra_deg),
            dec_deg: Some(dec + wcs_off_dec_deg),
            ref_flux_r15: 800.0,
            ref_flux_r25: 1000.0,
            ref_flux_r35: 1050.0,
            ref_snr: 120.0,
            fwhm_px: 2.0,
            sharpness: 0.72,
            roundness: 0.02,
            psf_chi2: 1.0,
            is_extended: false,
        });
    }

    // Extended host galaxy at (2044, 2044) hosting a +85% calibrated Type Ia SN in Visit B!
    cat_a.push(ArchiveStar {
        id: 30,
        x_ref: 2044.0,
        y_ref: 2044.0,
        ra_deg: Some(ra0),
        dec_deg: Some(dec0),
        ref_flux_r15: 120.0,
        ref_flux_r25: 200.0,
        ref_flux_r35: 260.0,
        ref_snr: 22.0,
        fwhm_px: 4.5,
        sharpness: 0.35,
        roundness: 0.15,
        psf_chi2: 2.5,
        is_extended: true,
    });
    cat_b.push(ArchiveStar {
        id: 30,
        x_ref: 2044.0,
        y_ref: 2044.0,
        ra_deg: Some(ra0 + wcs_off_ra_deg),
        dec_deg: Some(dec0 + wcs_off_dec_deg),
        ref_flux_r15: 270.0,
        ref_flux_r25: 370.0,
        ref_flux_r35: 430.0,
        ref_snr: 38.0,
        fwhm_px: 3.1,
        sharpness: 0.55,
        roundness: 0.10,
        psf_chi2: 1.8,
        is_extended: true,
    });

    // Spurious bright-star diffraction knot in Visit B sitting inside Visit A's saturated core!
    let sat_x = 1500.0;
    let sat_y = 1500.0;
    let sat_ra = ra0 + (sat_x - 2044.0) * scale_deg_px / cosd;
    let sat_dec = dec0 + (sat_y - 2044.0) * scale_deg_px;
    cat_b.push(ArchiveStar {
        id: 31,
        x_ref: sat_x + 4.0,
        y_ref: sat_y + 3.0,
        ra_deg: Some(sat_ra + wcs_off_ra_deg),
        dec_deg: Some(sat_dec + wcs_off_dec_deg),
        ref_flux_r15: 500.0,
        ref_flux_r25: 600.0,
        ref_flux_r35: 650.0,
        ref_snr: 80.0,
        fwhm_px: 2.2,
        sharpness: 0.70,
        roundness: 0.05,
        psf_chi2: 1.2,
        is_extended: false,
    });

    let sat_core = SaturatedCoreFootprint {
        centroid_x: sat_x,
        centroid_y: sat_y,
        r_eq_px: 25.0,
        area_px: 1960,
        bbox: [1470, 1470, 1530, 1530],
        cause: "saturated".into(),
        edge_touch: false,
    };

    for (arc_v, cat_v, sat_v, obs_label) in [
        (&arc_a, &cat_a, Some(vec![sat_core]), "ngc_v03"),
        (&arc_b, &cat_b, None, "ngc_v04"),
    ] {
        let dig = arc_v.save_catalog(cat_v).unwrap();
        let prof = ExtractionProfile::default();
        let mut mv = ArchiveManifest {
            schema_version: ARCHIVE_SCHEMA_VERSION,
            extractor_version: "0.3.0".into(),
            profile_digest: prof.digest(),
            extraction_profile: prof,
            detector: Some("WFI04".into()),
            filter: Some("F146".into()),
            master_obs_id: obs_label.into(),
            pixel_scale_arcsec: 0.11,
            pixel_area_sr: 2.84e-13,
            ra_v1: Some(ra0),
            dec_v1: Some(dec0),
            catalog_digest: dig,
            master_stars_count: cat_v.len(),
            total_detected_ref_stars: cat_v.len(),
            stamps_archived: false,
            stamp_size: 0,
            transients_archived: false,
            ref_frame_digest: None,
            master_dia_digest: None,
            ref_diff_bootstrap_obs_ids: None,
            saturated_cores: sat_v,
            snapshot_digest: String::new(),
            raw_bytes_ingested_total: 0,
            archive_bytes_total: 0,
            compression_ratio: 0.0,
            epochs: Vec::new(),
        };
        arc_v.save_manifest(&mut mv).unwrap();
    }

    let rep = link_visits_cross_match(&[dir_a, dir_b], None).unwrap();
    assert_eq!(
        rep.matched_star_pairs, 31,
        "WCS shift registration must match all 30 steady stars + 1 host galaxy despite 0.79\" offset"
    );
    assert!(
        rep.cross_visit_new_sources.is_empty(),
        "WCS shift + saturated-core guard must produce 0 false NEW_SOURCE_TRANSIENTs, got {:?}",
        rep.cross_visit_new_sources
    );
    assert_eq!(
        rep.cross_visit_brightenings.len(),
        1,
        "Must detect the +85% host-embedded supernova brightening"
    );
    let sn = &rep.cross_visit_brightenings[0];
    assert!(sn.host_embedded);
    assert_eq!(sn.star_id_in_bright, 30);
    assert!(sn.delta_mag < -0.5);
    assert!(sn.brightening_snr >= 6.0);

    let _ = fs::remove_dir_all(&root);
}
