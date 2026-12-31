use roman_star_analyzer::archive::{
    ArchiveEpochEntry, ArchiveManifest, ArchiveStar, ExtractionProfile, RawStarEpoch, RomanArchive,
    ARCHIVE_SCHEMA_VERSION,
};
use roman_star_analyzer::confidence::{
    evaluate_mover_confidence, evaluate_new_source_confidence, evaluate_stellar_confidence,
    Confidence, Disposition, ReasonCode, StellarConfidenceInput, CONFIDENCE_POLICY_VERSION,
};
use roman_star_analyzer::planet::{DiscoveryGroup, PlanetAnalysis, TransitFit};
use roman_star_analyzer::share::{build_community_inventory, VerificationReceipt};
use roman_star_analyzer::timeseries::{reanalyze_archive, Affine2D, ReanalyzeConfig};
use roman_star_analyzer::transients::{
    Rctd1Detection, Rctd1Epoch, TRANSIENT_FLAG_BLANK_SKY, TRANSIENT_FLAG_HAS_WCS,
};
use std::fs;

fn round_psf_stamp() -> Vec<f32> {
    let mut s = vec![0.0f32; 81];
    for r in 0..9 {
        for c in 0..9 {
            let d2 = ((r as f32 - 4.0).powi(2) + (c as f32 - 4.0).powi(2)) / (2.0 * 0.9 * 0.9);
            s[r * 9 + c] = 100.0 * (-d2).exp();
        }
    }
    s
}

#[test]
fn confidence_engine_three_tier_boundaries_and_hard_vetoes() {
    // 1. Hard-vetoed transit -> VETOED (never HIGH, MEDIUM, or LOW)
    let strong_tr = PlanetAnalysis {
        transit: Some(TransitFit {
            period_hr: Some(6.0),
            t_mid_hr: 2.0,
            duration_hr: 0.8,
            depth: 0.02,
            rp_over_rs: 0.141,
            est_radius_earth: 15.0,
            est_radius_jupiter: 1.34,
            est_mass_earth: 300.0,
            est_mass_jupiter: 0.94,
            assumed_host_r_sun: 1.0,
            bls_snr: 12.0,
            beta_red: 1.0,
            valid_in_transit: 5,
            odd_even_ratio: Some(1.02),
            sec_eclipse_snr: 0.5,
            regime: "jupiter".into(),
            model_rel_flux: vec![1.0; 20],
        }),
        valid_epochs_used: 20,
        ..Default::default()
    };
    let veto_dec = evaluate_stellar_confidence(&StellarConfidenceInput {
        discovery_group: DiscoveryGroup::PlanetOrLens,
        classification: "transit_candidate",
        vetting_status: "PSF_MISMATCH",
        clean_epochs: 20,
        amp_mag: 0.02,
        max_dip_sigma: 8.0,
        max_spike_sigma: 1.0,
        planet_analysis: &strong_tr,
        psf_confirmed: false,
        dia_confirmed: false,
        psf_available: true,
        hard_vetoes: vec![ReasonCode::PsfContradicted],
        ambiguity_reasons: Vec::new(),
    });
    assert_eq!(veto_dec.disposition, Disposition::Vetoed);
    assert_eq!(veto_dec.confidence_label(), "VETOED");
    assert_eq!(veto_dec.policy_version, CONFIDENCE_POLICY_VERSION);

    // 2. Clean 20-epoch transit with PSF confirmation -> HIGH
    let high_dec = evaluate_stellar_confidence(&StellarConfidenceInput {
        discovery_group: DiscoveryGroup::PlanetOrLens,
        classification: "transit_candidate",
        vetting_status: "PASS",
        clean_epochs: 20,
        amp_mag: 0.02,
        max_dip_sigma: 8.0,
        max_spike_sigma: 1.0,
        planet_analysis: &strong_tr,
        psf_confirmed: true,
        dia_confirmed: true,
        psf_available: true,
        hard_vetoes: Vec::new(),
        ambiguity_reasons: Vec::new(),
    });
    assert_eq!(
        high_dec.disposition,
        Disposition::Eligible(Confidence::High)
    );

    // 3. Odd/even ambiguous 20-epoch transit -> MEDIUM (ODD_EVEN_AMBIGUOUS)
    let mut oe_tr = strong_tr.clone();
    oe_tr.transit.as_mut().unwrap().odd_even_ratio = Some(1.65);
    let med_oe = evaluate_stellar_confidence(&StellarConfidenceInput {
        discovery_group: DiscoveryGroup::PlanetOrLens,
        classification: "transit_candidate",
        vetting_status: "PASS",
        clean_epochs: 20,
        amp_mag: 0.02,
        max_dip_sigma: 8.0,
        max_spike_sigma: 1.0,
        planet_analysis: &oe_tr,
        psf_confirmed: true,
        dia_confirmed: false,
        psf_available: true,
        hard_vetoes: Vec::new(),
        ambiguity_reasons: Vec::new(),
    });
    assert_eq!(
        med_oe.disposition,
        Disposition::Eligible(Confidence::Medium)
    );
    assert!(med_oe.reasons.contains(&ReasonCode::OddEvenAmbiguous));

    // 4. Sparse 10-epoch clean transit -> LOW (SPARSE_COVERAGE)
    let low_sparse = evaluate_stellar_confidence(&StellarConfidenceInput {
        discovery_group: DiscoveryGroup::PlanetOrLens,
        classification: "transit_candidate",
        vetting_status: "PASS",
        clean_epochs: 10,
        amp_mag: 0.02,
        max_dip_sigma: 8.0,
        max_spike_sigma: 1.0,
        planet_analysis: &strong_tr,
        psf_confirmed: true,
        dia_confirmed: false,
        psf_available: true,
        hard_vetoes: Vec::new(),
        ambiguity_reasons: Vec::new(),
    });
    assert_eq!(
        low_sparse.disposition,
        Disposition::Eligible(Confidence::Low)
    );
    assert!(low_sparse.reasons.contains(&ReasonCode::SparseCoverage));

    // 5. Unexplained signal never reaches HIGH (caps at MEDIUM >= 6σ, LOW < 6σ)
    let unexp_med = evaluate_stellar_confidence(&StellarConfidenceInput {
        discovery_group: DiscoveryGroup::UnexplainedSignal,
        classification: "variable_star",
        vetting_status: "PASS",
        clean_epochs: 24,
        amp_mag: 0.15,
        max_dip_sigma: 7.5,
        max_spike_sigma: 1.2,
        planet_analysis: &PlanetAnalysis {
            valid_epochs_used: 24,
            ..Default::default()
        },
        psf_confirmed: true,
        dia_confirmed: false,
        psf_available: true,
        hard_vetoes: Vec::new(),
        ambiguity_reasons: Vec::new(),
    });
    assert_eq!(
        unexp_med.disposition,
        Disposition::Eligible(Confidence::Medium)
    );

    // 6. Movers: 8-frame clean WCS fast asteroid -> HIGH; 5-frame -> MEDIUM; no WCS -> LOW
    assert_eq!(
        evaluate_mover_confidence(8, true, 0.55, 180.0, 22.0, 4).disposition,
        Disposition::Eligible(Confidence::High)
    );
    assert_eq!(
        evaluate_mover_confidence(5, true, 0.60, 40.0, 12.0, 2).disposition,
        Disposition::Eligible(Confidence::Medium)
    );
    assert_eq!(
        evaluate_mover_confidence(8, false, 0.50, 180.0, 22.0, 4).disposition,
        Disposition::Eligible(Confidence::Low)
    );

    // 7. New sources: 6-ep dithered blank-sky -> HIGH; 4-ep crowded -> MEDIUM; 3-ep -> LOW; 0 stamps -> INSUFFICIENT
    assert_eq!(
        evaluate_new_source_confidence(6, 3, true, 0.12, 15.0, 3, 0.2).disposition,
        Disposition::Eligible(Confidence::High)
    );
    let crowded_ns = evaluate_new_source_confidence(6, 3, true, 0.15, 12.0, 3, 4.5);
    assert_eq!(
        crowded_ns.disposition,
        Disposition::Eligible(Confidence::Medium)
    );
    assert!(crowded_ns.reasons.contains(&ReasonCode::CrowdedField));
    assert_eq!(
        evaluate_new_source_confidence(3, 2, true, 0.15, 9.0, 2, 0.1).disposition,
        Disposition::Eligible(Confidence::Low)
    );
    assert_eq!(
        evaluate_new_source_confidence(6, 3, true, 0.12, 15.0, 0, 0.1).disposition,
        Disposition::InsufficientEvidence
    );
}

#[test]
fn det_v8_preserves_medium_followups_excludes_vetoed_and_fails_closed_on_corrupt_rctd1() {
    let dir = std::env::temp_dir().join(format!(
        "roman_det_v8_phase1_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&dir);
    let shard_dir = dir.join("gbtds_f1_wfi01").join("alice");
    let arc = RomanArchive::open_or_create(&shard_dir).unwrap();

    let n_stars = 70usize;
    let n_epochs = 20usize;
    let catalog: Vec<ArchiveStar> = (0..n_stars)
        .map(|id| ArchiveStar {
            id,
            x_ref: 200.0 + (id % 10) as f64 * 120.0,
            y_ref: 200.0 + (id / 10) as f64 * 120.0,
            ra_deg: Some(266.4 + id as f64 * 0.001),
            dec_deg: Some(-29.0 + id as f64 * 0.001),
            ref_flux_r15: 900.0,
            ref_flux_r25: 1000.0,
            ref_flux_r35: 1050.0,
            ref_snr: 90.0,
            fwhm_px: 2.0,
            sharpness: 0.35,
            roundness: 0.02,
            psf_chi2: 1.0,
            is_extended: false,
        })
        .collect();
    let cat_dig = arc.save_catalog(&catalog).unwrap();
    let profile = ExtractionProfile::default();
    let mut manifest = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: "test".into(),
        extraction_profile: profile.clone(),
        profile_digest: profile.digest(),
        catalog_digest: cat_dig,
        snapshot_digest: String::new(),
        master_obs_id: "r0105402002001001001_0001_wfi01_f146_cal".into(),
        filter: Some("F146".into()),
        detector: Some("WFI01".into()),
        pixel_scale_arcsec: 0.11,
        pixel_area_sr: 2.84e-13,
        ra_v1: Some(266.4),
        dec_v1: Some(-29.0),
        total_detected_ref_stars: n_stars,
        master_stars_count: n_stars,
        stamp_size: 15,
        stamps_archived: false,
        transients_archived: true,
        ref_frame_digest: None,
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
        raw_bytes_ingested_total: 20_000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };

    let stamp = round_psf_stamp();
    for ei in 0..n_epochs {
        let obs_id = format!("r0105402002001001{:03}_0001_wfi01_f146_cal", ei + 1);
        let hrs = ei as f64 * 0.5;
        let recs: Vec<RawStarEpoch> = (0..n_stars)
            .map(|id| {
                // Star 0: clean 2-point PSF+DIA confirmed dip -> MEDIUM (CADENCE_LIMITED_2PT)
                // Star 1: PSF-contradicted 3-point dip -> VETOED (PSF_CONTRADICTED)
                // Star 2: clean 3-point PSF+DIA confirmed transit -> HIGH
                // Star 3: chip-wide positive spike artifact on epochs 10..12 -> VETOED (CHIP_SYSTEMATIC)
                let (mult_r25, mult_psf, mult_dia) = if id == 0 && (ei == 6 || ei == 7) {
                    (0.96, 0.96, 0.96)
                } else if id == 1 && (4..7).contains(&ei) {
                    (0.96, 1.0, 1.0)
                } else if id == 2 && (13..16).contains(&ei) {
                    (0.96, 0.96, 0.96)
                } else if id == 3 && (10..13).contains(&ei) {
                    (1.06, 1.06, 1.06)
                } else if (20..35).contains(&id) && (10..13).contains(&ei) {
                    // 15/70 (> 21%) of quiet stars spike +5% on epochs 10..12 -> chip-wide spike systematic!
                    (1.05, 1.05, 1.05)
                } else {
                    (1.0, 1.0, 1.0)
                };
                RawStarEpoch {
                    flux_r15: 900.0 * mult_r25,
                    flux_r25: 1000.0 * mult_r25,
                    flux_r35: 1050.0 * mult_r25,
                    err_r15: 1.0,
                    err_r25: 1.0,
                    err_r35: 1.0,
                    sky_bg: 1.0,
                    sky_rms: 0.1,
                    dx_px: 0.0,
                    dy_px: 0.0,
                    dq_r15: 0,
                    dq_r25: 0,
                    dq_r35: 0,
                    flags: RawStarEpoch::FLAG_IN_BOUNDS
                        | RawStarEpoch::FLAG_CLEAN_R15
                        | RawStarEpoch::FLAG_CLEAN_R25
                        | RawStarEpoch::FLAG_CLEAN_R35
                        | RawStarEpoch::FLAG_HAS_PSF_DIA
                        | RawStarEpoch::FLAG_HAS_DIA,
                    flux_psf: 980.0 * mult_psf,
                    err_psf: 1.0,
                    flux_dia: 980.0 * mult_dia,
                    err_dia: 1.0,
                }
            })
            .collect();
        let (ef, psha, asha) = arc.save_epoch_records(&obs_id, &recs).unwrap();

        // Inject a 6-epoch dithered clean blank-sky supernova (epochs 2..8 -> HIGH)
        // and a 4-epoch crowded-field stationary source (epochs 14..18, ref_flux=4.0 -> MEDIUM)
        let mut dets = Vec::new();
        if (2..8).contains(&ei) {
            dets.push(Rctd1Detection {
                x_ref: 1800.0,
                y_ref: 1800.0,
                ra_deg: 266.45,
                dec_deg: -28.95,
                flux: 420.0,
                snr: 18.0,
                ref_flux: 0.1,
                peak_conc: 0.30,
                roundness: 0.02,
                neg_dipole_ratio: 0.04,
                nearest_star_sep_px: 30.0,
                flags: TRANSIENT_FLAG_BLANK_SKY | TRANSIENT_FLAG_HAS_WCS,
                stamp_9x9: stamp.clone(),
            });
        }
        if (14..18).contains(&ei) {
            dets.push(Rctd1Detection {
                x_ref: 2400.0,
                y_ref: 2400.0,
                ra_deg: 266.47,
                dec_deg: -28.93,
                flux: 220.0,
                snr: 11.0,
                ref_flux: 4.0,
                peak_conc: 0.29,
                roundness: 0.03,
                neg_dipole_ratio: 0.05,
                nearest_star_sep_px: 20.0,
                flags: TRANSIENT_FLAG_BLANK_SKY | TRANSIENT_FLAG_HAS_WCS,
                stamp_9x9: stamp.clone(),
            });
        }
        let mut cat_pref = [0u8; 16];
        cat_pref.copy_from_slice(&manifest.catalog_digest.as_bytes()[..16]);
        let mid_iso = format!("2026-10-01T{:02}:{:02}:30Z", (ei / 2) % 24, (ei % 2) * 30);
        let mjd_mid =
            roman_star_analyzer::cutout::parse_iso_seconds(&mid_iso).unwrap() / 86400.0 + 40587.0;
        let rctd = Rctd1Epoch {
            mjd_mid,
            sky_sigma: 1.0,
            p_t: 1.0,
            catalog_digest_prefix: cat_pref,
            detections: dets,
        };
        let (tf, tsha) = arc.save_epoch_transients(&obs_id, &rctd).unwrap();
        let dither = (ei % 4) as f64 * 2.5;
        manifest.epochs.push(ArchiveEpochEntry {
            obs_id: obs_id.clone(),
            source_uri: format!(
                "https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/{obs_id}.asdf"
            ),
            start_time: format!("2026-10-01T{:02}:{:02}:00Z", (ei / 2) % 24, (ei % 2) * 30),
            mid_time: Some(mid_iso),
            exp_time_s: Some(60.0),
            hours_since_start: hrs,
            filter: Some("F146".into()),
            detector: Some("WFI01".into()),
            conversion_megajanskys: Some(0.215),
            raw_bytes: 1000,
            input_sha256: format!("{:064x}", ei + 1),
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
            affine: Affine2D {
                a0: dither,
                a1: 1.0,
                a2: 0.0,
                b0: -dither,
                b1: 0.0,
                b2: 1.0,
            },
            shift_x: dither,
            shift_y: -dither,
            rotation_arcsec: 0.0,
            align_rms_px: 0.01,
            matched_align_stars: n_stars,
            alignment_accepted: true,
            global_sky_bg: 1.0,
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
        });
    }
    arc.save_manifest(&mut manifest).unwrap();
    let receipt = VerificationReceipt {
        schema_version: 1,
        sector_id: "gbtds_f1_wfi01".into(),
        contributor: "alice".into(),
        profile_digest: manifest.profile_digest.clone(),
        catalog_digest: manifest.catalog_digest.clone(),
        snapshot_digest: manifest.snapshot_digest.clone(),
        trust_tier: "ci_replay_verified".into(),
        epochs_replayed: 1,
        all_exact_payload_match: true,
        replay_passed: true,
        verified_at: "2026-12-31T00:00:00Z".into(),
    };
    fs::write(
        shard_dir.join("verification.json"),
        serde_json::to_vec_pretty(&receipt).unwrap(),
    )
    .unwrap();

    let (_sum, pkts) = reanalyze_archive(&arc, &ReanalyzeConfig::default()).unwrap();
    let p0 = pkts
        .iter()
        .find(|p| p.star_id == 0)
        .expect("2-pt PSF dip #0");
    assert_eq!(p0.vetting_status, "PASS");
    assert_eq!(p0.confidence.as_deref(), Some("MEDIUM"));
    assert!(p0
        .confidence_reasons
        .contains(&"CADENCE_LIMITED_2PT".to_string()));

    let p1 = pkts
        .iter()
        .find(|p| p.star_id == 1)
        .expect("PSF mismatch #1");
    assert_eq!(p1.vetting_status, "PSF_MISMATCH");
    assert_eq!(p1.confidence.as_deref(), Some("VETOED"));

    let p2 = pkts
        .iter()
        .find(|p| p.star_id == 2)
        .expect("Clean 3-pt transit #2");
    assert_eq!(p2.vetting_status, "PASS");
    assert_eq!(p2.confidence.as_deref(), Some("HIGH"));

    let p3 = pkts.iter().find(|p| p.star_id == 3).expect("Chip spike #3");
    assert_eq!(p3.vetting_status, "EPOCH_SYSTEMATIC");
    assert_eq!(p3.confidence.as_deref(), Some("VETOED"));

    // Inventory MUST publish HIGH #2, MEDIUM #0, exclude VETOED #1 & #3, and separate
    // 6-ep dithered SN (HIGH) from 4-ep crowded SN (MEDIUM)!
    let inv = build_community_inventory(std::slice::from_ref(&dir), &dir.join("inv.json")).unwrap();
    assert!(
        inv.skipped_shards.is_empty(),
        "Unexpected skipped shards: {:?}",
        inv.skipped_shards
    );
    assert!(
        inv.discoveries
            .iter()
            .any(|d| d.star_id == 2 && d.confidence.as_deref() == Some("HIGH")),
        "Expected HIGH star #2, got discoveries={:?}",
        inv.discoveries
    );
    assert!(inv
        .discoveries
        .iter()
        .any(|d| d.star_id == 0 && d.confidence.as_deref() == Some("MEDIUM")));
    assert!(!inv
        .discoveries
        .iter()
        .any(|d| d.star_id == 1 || d.star_id == 3));
    assert_eq!(inv.total_planet_candidates, 1);
    assert_eq!(
        inv.group_counts_high.get("planet_or_lens").copied(),
        Some(1)
    );
    assert_eq!(
        inv.group_counts_medium.get("planet_or_lens").copied(),
        Some(1)
    );
    assert_eq!(
        inv.group_counts_high.get("explosion_transient").copied(),
        Some(1)
    );
    assert_eq!(
        inv.group_counts_medium.get("explosion_transient").copied(),
        Some(1)
    );

    // Fail-closed transient reanalysis:
    // 1) Swapping one valid RCTD1 file with another epoch's valid RCTD1 file MUST fail closed!
    let tf0 = manifest.epochs[0].transient_file.as_ref().unwrap().clone();
    let tf1 = manifest.epochs[1].transient_file.as_ref().unwrap().clone();
    let saved_tf0 = fs::read(shard_dir.join(&tf0)).unwrap();
    fs::copy(shard_dir.join(&tf1), shard_dir.join(&tf0)).unwrap();
    assert!(
        reanalyze_archive(&arc, &ReanalyzeConfig::default()).is_err(),
        "Swapped valid RCTD1 transient file must fail closed on digest/mjd verification"
    );
    // 2) Corrupting an RCTD1 file MUST fail closed even when < 3 transient epochs exist!
    fs::write(shard_dir.join(&tf0), &saved_tf0).unwrap();
    for ep in manifest.epochs.iter_mut().skip(2) {
        ep.transient_file = None;
        ep.transient_sha256 = None;
        ep.transient_count = None;
    }
    arc.save_manifest(&mut manifest).unwrap();
    fs::write(shard_dir.join(&tf0), b"CORRUPT_RCTD1").unwrap();
    assert!(
        reanalyze_archive(&arc, &ReanalyzeConfig::default()).is_err(),
        "Corrupted RCTD1 transient file with only 2 transient epochs must still fail closed"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn astra_gate1_regressions_large_chip_spike_psf_blended_bypass_and_2pt_eb() {
    let dir = std::env::temp_dir().join(format!(
        "roman_astra_g1_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&dir);
    let shard_dir = dir.join("gbtds_f1_wfi01").join("alice");
    let arc = RomanArchive::open_or_create(&shard_dir).unwrap();

    let n_stars = 70usize;
    let n_epochs = 20usize;
    let catalog: Vec<ArchiveStar> = (0..n_stars)
        .map(|id| ArchiveStar {
            id,
            x_ref: 200.0 + (id % 10) as f64 * 120.0,
            y_ref: 200.0 + (id / 10) as f64 * 120.0,
            ra_deg: Some(266.4 + id as f64 * 0.001),
            dec_deg: Some(-29.0 + id as f64 * 0.001),
            ref_flux_r15: 900.0,
            ref_flux_r25: 1000.0,
            ref_flux_r35: 1050.0,
            ref_snr: 90.0,
            fwhm_px: 2.0,
            sharpness: 0.35,
            roundness: 0.02,
            psf_chi2: 1.0,
            is_extended: false,
        })
        .collect();
    let cat_dig = arc.save_catalog(&catalog).unwrap();
    let profile = ExtractionProfile::default();
    let mut manifest = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: "test".into(),
        extraction_profile: profile.clone(),
        profile_digest: profile.digest(),
        catalog_digest: cat_dig,
        snapshot_digest: String::new(),
        master_obs_id: "r0105402002001001001_0001_wfi01_f146_cal".into(),
        filter: Some("F146".into()),
        detector: Some("WFI01".into()),
        pixel_scale_arcsec: 0.11,
        pixel_area_sr: 2.84e-13,
        ra_v1: Some(266.4),
        dec_v1: Some(-29.0),
        total_detected_ref_stars: n_stars,
        master_stars_count: n_stars,
        stamp_size: 15,
        stamps_archived: false,
        transients_archived: false,
        ref_frame_digest: None,
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
        raw_bytes_ingested_total: 20_000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };

    for ei in 0..n_epochs {
        let obs_id = format!("r0105402002001001{:03}_0001_wfi01_f146_cal", ei + 1);
        let hrs = ei as f64 * 0.5;
        let recs: Vec<RawStarEpoch> = (0..n_stars)
            .map(|id| {
                // Star 1: Astra P0 #2 — 6% r15 dip + 4% r25 dip with FLAT PSF/DIA -> MUST be PSF_MISMATCH/VETOED (never BLENDED_BINARY HIGH)!
                // Star 3 + stars 20..35: Astra P0 #1 — synchronized +25% (1.25x) chip-wide jump on epochs 10..12 -> MUST be EPOCH_SYSTEMATIC/VETOED (never HIGH flares)!
                let (m15, m25, mpsf, mdia) = if id == 1 && (4..7).contains(&ei) {
                    (0.94, 0.96, 1.0, 1.0)
                } else if (id == 3 || (20..35).contains(&id)) && (10..13).contains(&ei) {
                    (1.25, 1.25, 1.25, 1.25)
                } else {
                    (1.0, 1.0, 1.0, 1.0)
                };
                RawStarEpoch {
                    flux_r15: 900.0 * m15,
                    flux_r25: 1000.0 * m25,
                    flux_r35: 1050.0 * m25,
                    err_r15: 1.0,
                    err_r25: 1.0,
                    err_r35: 1.0,
                    sky_bg: 1.0,
                    sky_rms: 0.1,
                    dx_px: 0.0,
                    dy_px: 0.0,
                    dq_r15: 0,
                    dq_r25: 0,
                    dq_r35: 0,
                    flags: RawStarEpoch::FLAG_IN_BOUNDS
                        | RawStarEpoch::FLAG_CLEAN_R15
                        | RawStarEpoch::FLAG_CLEAN_R25
                        | RawStarEpoch::FLAG_CLEAN_R35
                        | RawStarEpoch::FLAG_HAS_PSF_DIA
                        | RawStarEpoch::FLAG_HAS_DIA,
                    flux_psf: 980.0 * mpsf,
                    err_psf: 1.0,
                    flux_dia: 980.0 * mdia,
                    err_dia: 1.0,
                }
            })
            .collect();
        let (ef, psha, asha) = arc.save_epoch_records(&obs_id, &recs).unwrap();
        manifest.epochs.push(ArchiveEpochEntry {
            obs_id: obs_id.clone(),
            source_uri: format!(
                "https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/{obs_id}.asdf"
            ),
            start_time: format!("2026-10-01T{:02}:{:02}:00Z", (ei / 2) % 24, (ei % 2) * 30),
            mid_time: None,
            exp_time_s: Some(60.0),
            hours_since_start: hrs,
            filter: Some("F146".into()),
            detector: Some("WFI01".into()),
            conversion_megajanskys: Some(0.215),
            raw_bytes: 1000,
            input_sha256: format!("{:064x}", ei + 1),
            input_etag: None,
            input_version_id: None,
            epoch_file: ef,
            payload_sha256: psha,
            artifact_sha256: asha,
            stamp_file: None,
            stamp_sha256: None,
            transient_file: None,
            transient_sha256: None,
            transient_count: None,
            affine: Affine2D::identity(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.01,
            matched_align_stars: n_stars,
            alignment_accepted: true,
            global_sky_bg: 1.0,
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
        });
    }
    arc.save_manifest(&mut manifest).unwrap();
    let receipt = VerificationReceipt {
        schema_version: 1,
        sector_id: "gbtds_f1_wfi01".into(),
        contributor: "alice".into(),
        profile_digest: manifest.profile_digest.clone(),
        catalog_digest: manifest.catalog_digest.clone(),
        snapshot_digest: manifest.snapshot_digest.clone(),
        trust_tier: "ci_replay_verified".into(),
        epochs_replayed: 1,
        all_exact_payload_match: true,
        replay_passed: true,
        verified_at: "2026-12-31T00:00:00Z".into(),
    };
    fs::write(
        shard_dir.join("verification.json"),
        serde_json::to_vec_pretty(&receipt).unwrap(),
    )
    .unwrap();

    let (_sum, pkts) = reanalyze_archive(
        &arc,
        &ReanalyzeConfig {
            top_candidates: 30,
            ..Default::default()
        },
    )
    .unwrap();
    let p1 = pkts
        .iter()
        .find(|p| p.star_id == 1)
        .expect("Star #1 present");
    assert_eq!(
        p1.vetting_status, "PSF_MISMATCH",
        "Flat-PSF deep r15 dip must be PSF_MISMATCH, never BLENDED_BINARY"
    );
    assert_eq!(p1.confidence.as_deref(), Some("VETOED"));

    let p3 = pkts
        .iter()
        .find(|p| p.star_id == 3)
        .expect("Star #3 present");
    assert_eq!(
        p3.vetting_status, "EPOCH_SYSTEMATIC",
        "Synchronized +25% chip-wide jump must be EPOCH_SYSTEMATIC, never a HIGH flare"
    );
    assert_eq!(p3.confidence.as_deref(), Some("VETOED"));

    let inv = build_community_inventory(std::slice::from_ref(&dir), &dir.join("inv.json")).unwrap();
    assert!(
        inv.discoveries.is_empty(),
        "Zero synchronized +25% spike flares or flat-PSF dipoles may publish to inventory, got {:?}",
        inv.discoveries
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn det_v9_visit_weighted_baseline_and_partial_eclipse_morphology() {
    use roman_star_analyzer::timeseries::{
        assign_visit_groups, is_partial_edge_eclipse, visit_weighted_median_flux, LightCurvePoint,
    };

    // 1. Exact time-reversal symmetry on uneven Bulge cadence (5,5,5,5,5,2,2,2,2,2 = 35 epochs)
    let visit_t = [0.0, 0.78, 1.57, 2.35, 3.135, 3.78, 4.14, 4.49, 4.85, 5.20];
    let visit_n = [5usize, 5, 5, 5, 5, 2, 2, 2, 2, 2];
    let mut hours_fwd = Vec::new();
    for (vi, &t0) in visit_t.iter().enumerate() {
        for k in 0..visit_n[vi] {
            hours_fwd.push(t0 + k as f64 * 0.0228);
        }
    }
    let t_max = *hours_fwd.last().unwrap();
    let hours_rev: Vec<f64> = hours_fwd.iter().rev().map(|&t| t_max - t).collect();

    let v_profile = [
        1.12f32, 1.10, 1.11, 1.00, 0.85, 0.70, 0.59, 0.49, 0.39, 0.35,
    ];
    let mut flux_fwd = Vec::new();
    for (vi, &f) in v_profile.iter().enumerate() {
        for _ in 0..visit_n[vi] {
            flux_fwd.push(f * 1000.0);
        }
    }
    let flux_rev: Vec<f32> = flux_fwd.iter().rev().copied().collect();
    let clean = vec![true; flux_fwd.len()];

    let (vg_fwd, nv_fwd) = assign_visit_groups(&hours_fwd);
    let (vg_rev, nv_rev) = assign_visit_groups(&hours_rev);
    assert_eq!(nv_fwd, 10);
    assert_eq!(nv_rev, 10);

    let med_fwd =
        visit_weighted_median_flux(&flux_fwd, &clean, &hours_fwd, &vg_fwd, nv_fwd).unwrap();
    let med_rev =
        visit_weighted_median_flux(&flux_rev, &clean, &hours_rev, &vg_rev, nv_rev).unwrap();
    assert!(
        (med_fwd - med_rev).abs() < 1e-4,
        "Time-weighted visit baseline must be time-reversal symmetric: fwd={med_fwd}, rev={med_rev}"
    );
    // In true clock time (0..5.2h), V1-V4 span 2.745h (52.8% of time) and V5-V10 span 2.455h (47.2%),
    // so the continuous clock-time median lands cleanly on V4 (1000.0) without over-weighting densely
    // packed V6-V10 visits (which would pull it down to 775 and create false outbursts)!
    assert!(
        (med_fwd - 1000.0).abs() < 1.0,
        "Expected continuous clock-time weighted median ~1000, got {med_fwd}"
    );

    // 2. Unit tests for `is_partial_edge_eclipse` across all morphological cases
    let mk_lc = |vals: &[f32]| -> Vec<LightCurvePoint> {
        let mut out = Vec::new();
        let mut idx = 0;
        for (vi, &rf) in vals.iter().enumerate() {
            for k in 0..visit_n[vi] {
                out.push(LightCurvePoint {
                    epoch_idx: idx,
                    hours: visit_t[vi] + k as f64 * 0.0228,
                    flux: rf * 1000.0,
                    flux_err: 5.0,
                    rel_flux: rf,
                    ab_mag: 18.5,
                    dx_px: 0.0,
                    dy_px: 0.0,
                    dq_clean: true,
                });
                idx += 1;
            }
        }
        out
    };
    let pa_empty = PlanetAnalysis::default();
    // Binary #366-like late drop (no egress) -> partial edge
    assert!(is_partial_edge_eclipse(&mk_lc(&v_profile), &pa_empty));
    // Exact time-reversed early rising egress -> partial edge
    let v_rev: Vec<f32> = v_profile.iter().rev().copied().collect();
    assert!(is_partial_edge_eclipse(&mk_lc(&v_rev), &pa_empty));
    // Binary #376-like late drop flattening at V9-V10 (no egress) -> partial edge
    assert!(is_partial_edge_eclipse(
        &mk_lc(&[1.09, 1.08, 1.08, 1.00, 0.87, 0.72, 0.68, 0.62, 0.58, 0.58]),
        &pa_empty
    ));
    // Binary #397-like late eclipse WITH genuine recovery V9-V10 -> complete!
    assert!(!is_partial_edge_eclipse(
        &mk_lc(&[1.11, 1.10, 1.10, 1.00, 0.79, 0.58, 0.52, 0.53, 0.61, 0.73]),
        &pa_empty
    ));
    // Binary #371-like complete symmetric U-eclipse -> complete!
    assert!(!is_partial_edge_eclipse(
        &mk_lc(&[1.06, 1.01, 0.88, 0.67, 0.84, 0.97, 1.01, 1.06, 1.07, 1.04]),
        &pa_empty
    ));
    // Middle flat-bottomed total eclipse (V4-V6 tied at 0.50) -> complete!
    assert!(!is_partial_edge_eclipse(
        &mk_lc(&[1.0, 1.0, 1.0, 0.50, 0.50, 0.50, 1.0, 1.0, 1.0, 1.0]),
        &pa_empty
    ));

    // M2 regressions: `assign_visit_groups` must handle NaN midpoints without merging distinct
    // visits AND must handle unsorted timestamps chronologically!
    let hrs_with_nan = [
        0.0,
        0.02,
        f64::NAN,
        1.0,
        1.02,
        2.0,
        2.02,
        3.0,
        3.02,
        4.0,
        4.02,
    ];
    let (vg_nan, nv_nan) = assign_visit_groups(&hrs_with_nan);
    assert_eq!(
        nv_nan, 5,
        "NaN midpoint must never merge neighboring finite visits"
    );
    assert_eq!(vg_nan[2], usize::MAX);
    assert_ne!(vg_nan[1], vg_nan[3]);

    let hrs_unsorted = [5.0, 0.0, 2.0, 1.0, 4.0, 3.0];
    let (vg_unsorted, nv_unsorted) = assign_visit_groups(&hrs_unsorted);
    assert_eq!(
        nv_unsorted, 6,
        "Unsorted distinct visits must yield 6 visit groups"
    );
    assert_eq!(vg_unsorted, vec![5, 0, 2, 1, 4, 3]);

    // M3 regressions:
    // (a) Deep eclipse (rel_flux=0.20, baseline SNR 20 -> flux_err/med_f = 0.05) must NOT inflate
    //     error 5x by dividing by faint flux! Genuine 5-sigma recovery to 0.45 must pass as complete.
    let deep_recover_pts: Vec<LightCurvePoint> = [1.0f32, 1.0, 0.9, 0.6, 0.3, 0.20, 0.45]
        .iter()
        .enumerate()
        .map(|(i, &rf)| LightCurvePoint {
            epoch_idx: i,
            hours: i as f64 * 0.5,
            flux: rf * 1000.0,
            flux_err: 50.0, // 5% of baseline (SNR 20), NOT 25% of baseline!
            rel_flux: rf,
            ab_mag: 18.5,
            dx_px: 0.0,
            dy_px: 0.0,
            dq_clean: true,
        })
        .collect();
    assert!(
        !is_partial_edge_eclipse(&deep_recover_pts, &pa_empty),
        "Genuine 5-sigma egress from rel_flux=0.20 to 0.45 must not be falsely flagged partial"
    );
    // (b) Tied continuum maxima with different exposure counts (different v_err) must be
    //     strictly time-reversal symmetric!
    let mut tied_fwd = Vec::new();
    for k in 0..5 {
        tied_fwd.push(LightCurvePoint {
            epoch_idx: tied_fwd.len(),
            hours: k as f64 * 0.01,
            flux: 1000.0,
            flux_err: 75.0,
            rel_flux: 1.0,
            ab_mag: 18.5,
            dx_px: 0.0,
            dy_px: 0.0,
            dq_clean: true,
        });
    }
    for (h, rf) in [(1.0, 1.0f32), (2.0, 0.80), (3.0, 1.0)] {
        tied_fwd.push(LightCurvePoint {
            epoch_idx: tied_fwd.len(),
            hours: h,
            flux: rf * 1000.0,
            flux_err: 75.0,
            rel_flux: rf,
            ab_mag: 18.5,
            dx_px: 0.0,
            dy_px: 0.0,
            dq_clean: true,
        });
    }
    let tied_rev: Vec<LightCurvePoint> = tied_fwd
        .iter()
        .rev()
        .enumerate()
        .map(|(i, pt)| LightCurvePoint {
            epoch_idx: i,
            hours: 3.0 - pt.hours,
            ..pt.clone()
        })
        .collect();
    assert_eq!(
        is_partial_edge_eclipse(&tied_fwd, &pa_empty),
        is_partial_edge_eclipse(&tied_rev, &pa_empty),
        "Tied continuum maxima with different visit errors must be time-reversal symmetric"
    );
    // (c) Continuous cadence (< 4 visits): single noisy positive glitch at final exposure must NOT
    //     bypass partial-edge detection!
    let continuous_glitch: Vec<LightCurvePoint> =
        [1.0f32, 1.0, 1.0, 1.0, 0.95, 0.85, 0.72, 0.60, 0.55, 0.72]
            .iter()
            .enumerate()
            .map(|(i, &rf)| LightCurvePoint {
                epoch_idx: i,
                hours: i as f64 * 0.02, // < 0.15h gaps -> single continuous visit
                flux: rf * 1000.0,
                flux_err: 5.0,
                rel_flux: rf,
                ab_mag: 18.5,
                dx_px: 0.0,
                dy_px: 0.0,
                dq_clean: true,
            })
            .collect();
    assert!(
        is_partial_edge_eclipse(&continuous_glitch, &pa_empty),
        "Single noisy glitch at final exposure on continuous cadence must still flag partial edge"
    );

    // 3. End-to-end `reanalyze_archive` on uneven Bulge 5,5,5,5,5,2,2,2,2,2 archive with REAL
    //    ISO timestamps matching `hrs` (so `normalize_epoch_chronology` preserves all 10 visits!):
    //    Star #1 = complete U-eclipse (V4 min 0.65x, full recovery) -> HIGH & ranked ahead of Star #2
    //    Star #2 = deeper one-sided late edge drop (V1-V6 flat 1.0, V7-V10 drop to 0.45) -> MEDIUM PARTIAL_ECLIPSE_EDGE
    //    Star #3 = wide deep eclipse with V4 DQ-masked (gbtds_f5_wfi08 #6711) -> HIGH EclipsingBinary
    //    Star #4 = exact time-reversal of Star #3 (eclipse early, bright plateau late, master in-eclipse!) -> HIGH EclipsingBinary
    //    Star #5 = genuine 2.3x sustained nova outburst (r15/r25 = 0.62) -> HIGH ExplosionTransient on BOTH r25 AND r15!
    let dir = std::env::temp_dir().join(format!(
        "roman_det_v9_eb_morph_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&dir);
    let arc = RomanArchive::open_or_create(&dir).unwrap();

    let n_stars = 60usize;
    let catalog: Vec<ArchiveStar> = (0..n_stars)
        .map(|id| {
            // Star #4 is time-reversed Star #3 (in-eclipse at epoch 0 -> ref_flux = 0.65x);
            // Star #5 is a 2.3x sustained nova starting quiescent at epoch 0 (r15/r25 = 0.62 -> ref_flux = 0.43x).
            let (ref15, ref25, ref35) = if id == 4 {
                (720.0 * 0.65, 1000.0 * 0.65, 1040.0 * 0.65)
            } else if id == 5 {
                (620.0 * 0.43, 1000.0 * 0.43, 1040.0 * 0.43)
            } else {
                (720.0, 1000.0, 1040.0)
            };
            ArchiveStar {
                id,
                x_ref: 200.0 + (id % 10) as f64 * 250.0,
                y_ref: 200.0 + (id / 10) as f64 * 250.0,
                ra_deg: Some(266.4 + (id % 10) as f64 * 0.004),
                dec_deg: Some(-29.0 + (id / 10) as f64 * 0.004),
                ref_flux_r15: ref15,
                ref_flux_r25: ref25,
                ref_flux_r35: ref35,
                ref_snr: 200.0,
                fwhm_px: 2.1,
                sharpness: 0.72,
                roundness: 0.03,
                psf_chi2: 1.0,
                is_extended: false,
            }
        })
        .collect();
    let cat_digest = arc.save_catalog(&catalog).unwrap();
    let profile = ExtractionProfile::default();
    let mut manifest = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: "test".into(),
        extraction_profile: profile.clone(),
        profile_digest: profile.digest(),
        catalog_digest: cat_digest,
        snapshot_digest: String::new(),
        master_obs_id: "obs_000".into(),
        filter: Some("F146".into()),
        detector: Some("WFI03".into()),
        pixel_scale_arcsec: 0.11,
        pixel_area_sr: 2.84e-13,
        ra_v1: Some(266.4),
        dec_v1: Some(-29.0),
        total_detected_ref_stars: n_stars,
        master_stars_count: n_stars,
        stamp_size: 15,
        stamps_archived: false,
        transients_archived: false,
        ref_frame_digest: None,
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
        raw_bytes_ingested_total: 35_000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };

    let star1_u = [
        1.00f32, 0.99, 0.86, 0.65, 0.84, 0.98, 1.00, 1.00, 1.00, 1.00,
    ];
    let star2_edge = [
        1.00f32, 1.00, 1.00, 1.00, 1.00, 0.99, 0.82, 0.68, 0.54, 0.45,
    ];
    // Star #3: wide deep eclipse with V4 DQ-masked (real gbtds_f5_wfi08 #6711 failure mode):
    // must anchor to bright continuum and stay HIGH EclipsingBinary, NEVER ExplosionTransient!
    let star3_wide = [
        1.00f32, 0.99, 0.94, 0.85, 0.68, 0.56, 0.50, 0.50, 0.58, 0.65,
    ];
    let star4_wide_rev = [
        0.65f32, 0.58, 0.50, 0.50, 0.56, 0.68, 0.85, 0.94, 0.99, 1.00,
    ];
    let star5_nova = [
        0.43f32, 0.44, 0.95, 1.00, 0.99, 0.98, 0.97, 0.96, 0.95, 0.94,
    ];

    let mut ei = 0usize;
    for (vi, &t0) in visit_t.iter().enumerate() {
        for k in 0..visit_n[vi] {
            let hrs = t0 + k as f64 * 0.0228;
            let total_s = (hrs * 3600.0).round() as u64;
            let hh = total_s / 3600;
            let mm = (total_s % 3600) / 60;
            let ss = total_s % 60;
            let mid_s = total_s + 30;
            let mhh = mid_s / 3600;
            let mmm = (mid_s % 3600) / 60;
            let mss = mid_s % 60;
            let obs_id = format!("obs_{ei:03}");
            let mut recs = Vec::with_capacity(n_stars);
            for sid in 0..n_stars {
                let mult = if sid == 1 {
                    star1_u[vi]
                } else if sid == 2 {
                    star2_edge[vi]
                } else if sid == 3 {
                    star3_wide[vi]
                } else if sid == 4 {
                    star4_wide_rev[vi]
                } else if sid == 5 {
                    star5_nova[vi]
                } else {
                    1.0
                };
                let is_dq_masked = (sid == 3 && vi == 3) || (sid == 4 && vi == 6);
                let f25 = 1000.0 * mult;
                let f15 = if sid == 5 { 620.0 } else { 720.0 } * mult;
                let f35 = 1040.0 * mult;
                let clean_flags = if is_dq_masked {
                    RawStarEpoch::FLAG_IN_BOUNDS
                        | RawStarEpoch::FLAG_HAS_PSF_DIA
                        | RawStarEpoch::FLAG_HAS_DIA
                } else {
                    RawStarEpoch::FLAG_IN_BOUNDS
                        | RawStarEpoch::FLAG_CLEAN_R15
                        | RawStarEpoch::FLAG_CLEAN_R25
                        | RawStarEpoch::FLAG_CLEAN_R35
                        | RawStarEpoch::FLAG_HAS_PSF_DIA
                        | RawStarEpoch::FLAG_HAS_DIA
                };
                recs.push(RawStarEpoch {
                    flux_r15: f15,
                    flux_r25: f25,
                    flux_r35: f35,
                    err_r15: 4.0,
                    err_r25: 5.0,
                    err_r35: 6.0,
                    sky_bg: 1.0,
                    sky_rms: 0.1,
                    dx_px: 0.01,
                    dy_px: -0.01,
                    dq_r15: if is_dq_masked { 1 } else { 0 },
                    dq_r25: if is_dq_masked { 1 } else { 0 },
                    dq_r35: if is_dq_masked { 1 } else { 0 },
                    flags: clean_flags,
                    flux_psf: 980.0 * mult,
                    err_psf: 5.0,
                    flux_dia: 980.0 * mult,
                    err_dia: 5.0,
                });
            }
            let (ef, psha, asha) = arc.save_epoch_records(&obs_id, &recs).unwrap();
            manifest.epochs.push(ArchiveEpochEntry {
                obs_id: obs_id.clone(),
                source_uri: format!(
                    "https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/{obs_id}.asdf"
                ),
                start_time: format!("2026-10-01T{hh:02}:{mm:02}:{ss:02}Z"),
                mid_time: Some(format!("2026-10-01T{mhh:02}:{mmm:02}:{mss:02}Z")),
                exp_time_s: Some(60.0),
                hours_since_start: hrs,
                filter: Some("F146".into()),
                detector: Some("WFI03".into()),
                conversion_megajanskys: Some(0.215),
                raw_bytes: 1000,
                input_sha256: format!("{:064x}", ei + 1),
                input_etag: None,
                input_version_id: None,
                epoch_file: ef,
                payload_sha256: psha,
                artifact_sha256: asha,
                stamp_file: None,
                stamp_sha256: None,
                transient_file: None,
                transient_sha256: None,
                transient_count: None,
                affine: Affine2D::identity(),
                shift_x: 0.0,
                shift_y: 0.0,
                rotation_arcsec: 0.0,
                align_rms_px: 0.01,
                matched_align_stars: n_stars,
                alignment_accepted: true,
                global_sky_bg: 1.0,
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
            });
            ei += 1;
        }
    }
    arc.save_manifest(&mut manifest).unwrap();

    let (_sum, pkts) = reanalyze_archive(
        &arc,
        &ReanalyzeConfig {
            top_candidates: 12,
            ..Default::default()
        },
    )
    .unwrap();
    let idx1 = pkts
        .iter()
        .position(|p| p.star_id == 1)
        .expect("Star #1 (complete U-eclipse) must be in packets");
    let idx2 = pkts
        .iter()
        .position(|p| p.star_id == 2)
        .expect("Star #2 (partial edge drop) must be in packets");

    assert_eq!(
        pkts[idx1].discovery_group,
        Some(DiscoveryGroup::EclipsingBinary)
    );
    assert_eq!(pkts[idx1].confidence.as_deref(), Some("HIGH"));
    assert!(pkts[idx1].confidence_reasons.is_empty());

    assert_eq!(
        pkts[idx2].discovery_group,
        Some(DiscoveryGroup::EclipsingBinary)
    );
    assert_eq!(pkts[idx2].confidence.as_deref(), Some("MEDIUM"));
    assert!(
        pkts[idx2]
            .confidence_reasons
            .contains(&"PARTIAL_ECLIPSE_EDGE".to_string()),
        "Expected PARTIAL_ECLIPSE_EDGE on one-sided edge drop, got {:?}",
        pkts[idx2].confidence_reasons
    );
    assert!(
        idx1 < idx2,
        "Complete HIGH U-eclipse (idx={idx1}) must rank ahead of deeper MEDIUM partial edge drop (idx={idx2})"
    );
    let p3 = pkts
        .iter()
        .find(|p| p.star_id == 3)
        .expect("Star #3 (wide DQ-masked eclipse) must be in packets");
    // Blocker #4 assertion: real ISO timestamps preserved all 10 Bulge visits!
    let p1_hrs: Vec<f64> = pkts[idx1].light_curve.iter().map(|p| p.hours).collect();
    assert_eq!(
        assign_visit_groups(&p1_hrs).1,
        10,
        "End-to-end test must preserve all 10 Bulge visits after normalize_epoch_chronology"
    );
    assert_eq!(
        p3.discovery_group,
        Some(DiscoveryGroup::EclipsingBinary),
        "Wide deep eclipse with DQ-masked shoulder visit must stay EclipsingBinary, never ExplosionTransient"
    );
    assert_eq!(p3.confidence.as_deref(), Some("HIGH"));

    // Blocker #2 regression: time-reversed wide eclipse with in-eclipse master_obs_id MUST also
    // stay HIGH EclipsingBinary (exact time-reversal symmetry)!
    let p4 = pkts
        .iter()
        .find(|p| p.star_id == 4)
        .expect("Star #4 (time-reversed wide eclipse) must be in packets");
    assert_eq!(
        p4.discovery_group,
        Some(DiscoveryGroup::EclipsingBinary),
        "Time-reversed wide deep eclipse must stay EclipsingBinary even when master_obs_id is in-eclipse"
    );
    assert_eq!(p4.confidence.as_deref(), Some("HIGH"));

    // Blocker #3 regression: genuine 2.3x sustained nova MUST stay HIGH ExplosionTransient on
    // BOTH r25 AND r15 apertures!
    let p5_r25 = pkts
        .iter()
        .find(|p| p.star_id == 5)
        .expect("Star #5 (sustained nova) must be in packets on r25");
    assert_eq!(
        p5_r25.discovery_group,
        Some(DiscoveryGroup::ExplosionTransient)
    );
    assert_eq!(p5_r25.confidence.as_deref(), Some("HIGH"));

    let (_sum15, pkts15) = reanalyze_archive(
        &arc,
        &ReanalyzeConfig {
            top_candidates: 12,
            aperture: roman_star_analyzer::archive::ApertureChoice::R15,
            write_outputs: false,
            ..Default::default()
        },
    )
    .unwrap();
    let p5_r15 = pkts15
        .iter()
        .find(|p| p.star_id == 5)
        .expect("Star #5 (sustained nova) must be in packets on r15");
    assert_eq!(
        p5_r15.discovery_group,
        Some(DiscoveryGroup::ExplosionTransient),
        "Sustained nova must never invert into an EclipsingBinary on --aperture r15"
    );
    assert_eq!(p5_r15.confidence.as_deref(), Some("HIGH"));

    // Blocker #1 regression: `lookup_object` (both WITH proof_packets.json AND uncached WITHOUT it)
    // must match `reanalyze_archive` on both wide eclipse (Star #3) and sustained nova (Star #5)!
    let lookup_cfg = roman_star_analyzer::lookup::LookupConfig {
        allow_online_resolve: false,
        enrich_online: false,
        fetch_rgb_cutouts: false,
        ..Default::default()
    };
    let roots = std::slice::from_ref(&dir);
    let d3_cached = roman_star_analyzer::lookup::lookup_object(roots, "#3", &lookup_cfg).unwrap();
    let max_rf_3_cached = d3_cached
        .light_curve
        .iter()
        .filter(|pt| pt.dq_clean_primary)
        .map(|pt| pt.rel_flux_primary)
        .fold(0.0f32, f32::max);
    assert!(
        max_rf_3_cached <= 1.05,
        "Cached lookup_object on wide eclipse must match reanalyze baseline (got max rel_flux={max_rf_3_cached})"
    );
    let _ = fs::remove_file(dir.join("analysis").join("proof_packets.json"));
    let d3_uncached = roman_star_analyzer::lookup::lookup_object(roots, "#3", &lookup_cfg).unwrap();
    assert_eq!(d3_uncached.classification, "eclipsing_binary");
    assert!((d3_uncached.median_ab_mag - p3.median_ab_mag).abs() < 0.05);
    let d5_uncached = roman_star_analyzer::lookup::lookup_object(roots, "#5", &lookup_cfg).unwrap();
    assert_eq!(d5_uncached.classification, "brightening_or_lens");
    assert!((d5_uncached.median_ab_mag - p5_r25.median_ab_mag).abs() < 0.05);

    let _ = fs::remove_dir_all(&dir);
}
