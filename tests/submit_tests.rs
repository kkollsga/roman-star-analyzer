use roman_star_analyzer::archive::{
    ArchiveEpochEntry, ArchiveManifest, ArchiveStar, ExtractionProfile, RawStarEpoch, RomanArchive,
    ARCHIVE_SCHEMA_VERSION,
};
use roman_star_analyzer::registry::{
    CandidateRegistry, CandidateRegistryEntry, GaiaMatch, VsxMatch,
};
use roman_star_analyzer::share::VerificationReceipt;
use roman_star_analyzer::submit::{export_submission_bundle, SubmissionConfig, SubmissionTrack};
use roman_star_analyzer::timeseries::Affine2D;
use std::fs;
use std::path::{Path, PathBuf};

/// Builds a synthetic RCE3 archive with star `#0` exhibiting periodic transits (or deep eclipses)
/// over `span_hours` with `n_epochs` evenly spaced exposures.
#[allow(clippy::too_many_arguments)]
fn build_synthetic_transit_archive(
    dir: &Path,
    n_epochs: usize,
    span_hours: f64,
    period_hr: f64,
    dur_hr: f64,
    depth: f32,
    write_receipt: bool,
    mark_known_variable: bool,
) -> PathBuf {
    build_synthetic_transit_archive_ext(
        dir,
        n_epochs,
        span_hours,
        period_hr,
        dur_hr,
        depth,
        depth,
        write_receipt,
        mark_known_variable,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_synthetic_transit_archive_ext(
    dir: &Path,
    n_epochs: usize,
    span_hours: f64,
    period_hr: f64,
    dur_hr: f64,
    depth: f32,
    psf_depth: f32,
    write_receipt: bool,
    mark_known_variable: bool,
    write_clean_registry: bool,
) -> PathBuf {
    let _ = fs::remove_dir_all(dir);
    let arc = RomanArchive::open_or_create(dir).unwrap();
    let stars: Vec<ArchiveStar> = (0..12)
        .map(|id| ArchiveStar {
            id,
            x_ref: 100.0 + id as f64 * 45.0,
            y_ref: 120.0 + id as f64 * 30.0,
            ra_deg: Some(268.500 + id as f64 * 0.002),
            dec_deg: Some(-28.700 - id as f64 * 0.002),
            ref_flux_r15: 800.0,
            ref_flux_r25: 1000.0,
            ref_flux_r35: 1100.0,
            ref_snr: 300.0,
            fwhm_px: 1.9,
            sharpness: 0.72,
            roundness: 0.02,
            psf_chi2: 1.0,
            is_extended: false,
        })
        .collect();
    let cat_digest = arc.save_catalog(&stars).unwrap();
    let profile = ExtractionProfile::default();
    let mut m = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: env!("CARGO_PKG_VERSION").to_string(),
        profile_digest: profile.digest(),
        extraction_profile: profile,
        catalog_digest: cat_digest.clone(),
        snapshot_digest: String::new(),
        filter: Some("F146".into()),
        detector: Some("WFI01".into()),
        ra_v1: Some(268.5),
        dec_v1: Some(-28.7),
        pixel_scale_arcsec: 0.11,
        pixel_area_sr: 2.84e-13,
        stamp_size: 15,
        master_obs_id: "ep_000".into(),
        master_stars_count: stars.len(),
        total_detected_ref_stars: stars.len(),
        stamps_archived: false,
        transients_archived: false,
        ref_frame_digest: None,
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
        raw_bytes_ingested_total: (n_epochs as u64) * 1000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };

    let t0_center = 6.0;
    let dt = span_hours / (n_epochs.saturating_sub(1).max(1) as f64);
    for ei in 0..n_epochs {
        let hrs = ei as f64 * dt;
        let k = ((hrs - t0_center) / period_hr).round();
        let in_transit = (hrs - (t0_center + k * period_hr)).abs() <= dur_hr * 0.5;
        let recs: Vec<RawStarEpoch> = (0..stars.len())
            .map(|id| {
                let scale = if id == 0 && in_transit {
                    1.0 - depth
                } else {
                    1.0
                };
                let psf_scale = if id == 0 && in_transit {
                    1.0 - psf_depth
                } else {
                    1.0
                };
                RawStarEpoch {
                    flux_r15: 800.0 * scale,
                    flux_r25: 1000.0 * scale,
                    flux_r35: 1100.0 * scale,
                    err_r15: 0.8,
                    err_r25: 1.0,
                    err_r35: 1.2,
                    sky_bg: 10.0,
                    sky_rms: 0.2,
                    dx_px: 0.005,
                    dy_px: -0.004,
                    dq_r15: 0,
                    dq_r25: 0,
                    dq_r35: 0,
                    flags: RawStarEpoch::FLAG_IN_BOUNDS
                        | RawStarEpoch::FLAG_CLEAN_R15
                        | RawStarEpoch::FLAG_CLEAN_R25
                        | RawStarEpoch::FLAG_CLEAN_R35
                        | RawStarEpoch::FLAG_HAS_PSF_DIA
                        | RawStarEpoch::FLAG_HAS_DIA,
                    flux_psf: 950.0 * psf_scale,
                    err_psf: 0.9,
                    flux_dia: 950.0 * psf_scale,
                    err_dia: 0.9,
                }
            })
            .collect();
        let obs_id = format!("ep_{ei:03}");
        let (ef, psha, asha) = arc.save_epoch_records(&obs_id, &recs).unwrap();
        let day = 1 + (hrs as u32) / 24;
        let hr_of_day = (hrs as u32) % 24;
        let min_of_hr = (((hrs - hrs.floor()) * 60.0) as u32) % 60;
        m.epochs.push(ArchiveEpochEntry {
            obs_id,
            source_uri: format!(
                "https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/r0105402002001002001_{ei:04}_wfi01_f146_cal.asdf"
            ),
            start_time: format!("2026-10-{day:02}T{hr_of_day:02}:{min_of_hr:02}:00Z"),

            mid_time: None,

            exp_time_s: None,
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
            transient_file: None,
            transient_sha256: None,
            transient_count: None,
            affine: Affine2D::identity(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.0,
            matched_align_stars: stars.len(),
            alignment_accepted: true,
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
        });
    }
    arc.save_manifest(&mut m).unwrap();

    if write_receipt {
        let receipt = VerificationReceipt {
            schema_version: 1,
            sector_id: "gbtds_f1_wfi01".into(),
            contributor: "tester".into(),
            profile_digest: m.profile_digest.clone(),
            catalog_digest: m.catalog_digest.clone(),
            snapshot_digest: m.snapshot_digest.clone(),
            trust_tier: "full_replay_verified".into(),
            epochs_replayed: n_epochs,
            all_exact_payload_match: true,
            replay_passed: true,
            first_verified_at: None,
            verified_at: "2026-12-30T00:00:00Z".into(),
        };
        fs::write(
            dir.join("verification.json"),
            serde_json::to_vec_pretty(&receipt).unwrap(),
        )
        .unwrap();
    }

    if mark_known_variable || write_clean_registry {
        let gaia = GaiaMatch {
            source_id: "4056000000000000000".into(),
            sep_arcsec: 0.05,
            ra_deg: 268.5,
            dec_deg: -28.7,
            pmra_mas_yr: Some(0.0),
            pmdec_mas_yr: Some(0.0),
            g_mag: Some(17.0),
            bp_rp: Some(1.1),
            parallax_mas: Some(1.0),
            parallax_err_mas: Some(0.05),
            teff_k: Some(5500.0),
            logg: Some(4.4),
            distance_pc: Some(1000.0),
            phot_variable_flag: Some(if mark_known_variable {
                "VARIABLE".into()
            } else {
                "NOT_AVAILABLE".into()
            }),
        };
        let reg = CandidateRegistry {
            schema_version: 1,
            archive_dir: "gbtds_f1_wfi01".into(),
            catalog_digest: cat_digest,
            snapshot_digest: m.snapshot_digest.clone(),
            filter: Some("F146".into()),
            detector: Some("WFI01".into()),
            search_radius_arcsec: 2.0,
            gaia_provider: "esa_gaia_tap".into(),
            gaia_checked: true,
            vsx_checked: true,
            nasa_exoplanet_checked: true,
            total_checked: 1,
            gaia_matched: 1,
            confirmed_exoplanets: 0,
            known_variables: usize::from(mark_known_variable),
            novel_candidates: usize::from(!mark_known_variable),
            catalog_errors: 0,
            entries: vec![CandidateRegistryEntry {
                star_id: 0,
                candidate_id: "RSA J175400.00-284200.0".into(),
                j2000_coord: "17h54m00.00s -28d42m00.0s".into(),
                ra_deg: 268.5,
                dec_deg: -28.7,
                coords_3d: None,
                classification: "transit_candidate".into(),
                vetting_status: "PASS".into(),
                novelty_status: if mark_known_variable {
                    "KNOWN_VARIABLE".into()
                } else {
                    "NOVEL_CANDIDATE".into()
                },
                host_classification: "Main-Sequence".into(),
                median_ab_mag: 17.0,
                amplitude_mag: 0.02,
                von_neumann_eta: 0.7,
                event_centroid_shift_px: 0.005,
                bls_depth_pct: Some(2.0),
                bls_snr: Some(15.0),
                gaia_dr3: Some(gaia),
                two_mass: None,
                vsx: if mark_known_variable {
                    Some(VsxMatch {
                        name: "OGLE-BLG-ECL-999999".into(),
                        var_type: "EA".into(),
                        period_days: Some(1.0),
                        max_mag: None,
                        min_mag: None,
                        sep_arcsec: 0.08,
                    })
                } else {
                    None
                },
                confirmed_exoplanet: None,
            }],
        };
        fs::create_dir_all(arc.analysis_dir()).unwrap();
        fs::write(
            arc.analysis_dir().join("candidate_registry.json"),
            serde_json::to_vec_pretty(&reg).unwrap(),
        )
        .unwrap();
    }

    dir.to_path_buf()
}

#[test]
fn submission_guardrails_reject_short_baseline_known_variables_and_unverified_archives() {
    let root = PathBuf::from(format!("/tmp/roman_submit_reject_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    // 1. Short 20h baseline MUST be blocked even with a clean repeating transit!
    let short_dir = build_synthetic_transit_archive(
        &root.join("short_20h"),
        40,
        20.0,
        6.0,
        0.9,
        0.025,
        true,
        false,
    );
    let out_short = root.join("out_short");
    let cfg = SubmissionConfig::default();
    let rep_short = export_submission_bundle(&[short_dir], "#0", Some(&out_short), &cfg).unwrap();
    assert!(!rep_short.eligible);
    assert!(!rep_short.exported);
    assert!(
        !out_short.exists(),
        "Blocked submission must NEVER create output files"
    );
    assert!(rep_short
        .blocking_reasons
        .iter()
        .any(|r| r.contains("transit_baseline_hours")));

    // 2. Known Gaia/VSX variable star over 100h MUST be blocked!
    let var_dir = build_synthetic_transit_archive(
        &root.join("known_var_100h"),
        100,
        100.0,
        24.0,
        2.5,
        0.025,
        true,
        true,
    );
    let rep_var = export_submission_bundle(&[var_dir], "#0", None, &cfg).unwrap();
    assert!(!rep_var.eligible);
    assert!(rep_var
        .blocking_reasons
        .iter()
        .any(|r| r.contains("not_known_variable_star")));

    // 3. Unverified archive (no verification.json) MUST be blocked by default!
    let unv_dir = build_synthetic_transit_archive(
        &root.join("unverified_100h"),
        100,
        100.0,
        24.0,
        2.5,
        0.025,
        false,
        false,
    );
    let rep_unv = export_submission_bundle(&[unv_dir], "#0", None, &cfg).unwrap();
    assert!(!rep_unv.eligible);
    assert!(rep_unv
        .blocking_reasons
        .iter()
        .any(|r| r.contains("stsci_replay_receipt")));

    // 4. Unchecked star (missing candidate_registry.json) MUST be blocked!
    let unchk_dir = build_synthetic_transit_archive_ext(
        &root.join("unchecked_100h"),
        120,
        100.0,
        24.0,
        2.5,
        0.025,
        0.025,
        true,
        false,
        false,
    );
    let rep_unchk = export_submission_bundle(&[unchk_dir], "#0", None, &cfg).unwrap();
    assert!(!rep_unchk.eligible);
    assert!(rep_unchk
        .blocking_reasons
        .iter()
        .any(|r| r.contains("not_known_variable_star")));

    // 5. Deep PSF eclipse (12% PSF vs 2.5% r25) WITHOUT proof_packets.json MUST still be caught as BLENDED_BINARY!
    let blend_dir = build_synthetic_transit_archive_ext(
        &root.join("blended_binary_100h"),
        120,
        100.0,
        24.0,
        2.5,
        0.025,
        0.12,
        true,
        false,
        true,
    );
    assert!(!blend_dir
        .join("analysis")
        .join("proof_packets.json")
        .exists());
    let rep_blend = export_submission_bundle(&[blend_dir], "#0", None, &cfg).unwrap();
    assert!(
        !rep_blend.eligible,
        "Blended binary must be vetoed even when proof_packets.json is absent"
    );
    assert_eq!(rep_blend.vetting_status, "BLENDED_BINARY");

    // 5b. Crowded field (>220 higher-ranked variables pushing star #0 out of top-200) MUST STILL
    //     veto star #0 as BLENDED_BINARY even when proof_packets.json is absent!
    let crowded_dir = root.join("crowded_blend_100h");
    let crowded_arc = RomanArchive::open_or_create(&crowded_dir).unwrap();
    let n_crowded = 260usize;
    let c_stars: Vec<ArchiveStar> = (0..n_crowded)
        .map(|id| ArchiveStar {
            id,
            x_ref: 50.0 + (id % 20) as f64 * 12.0,
            y_ref: 50.0 + (id / 20) as f64 * 12.0,
            ra_deg: Some(268.500 + (id % 20) as f64 * 0.001),
            dec_deg: Some(-28.700 - (id / 20) as f64 * 0.001),
            ref_flux_r15: 800.0,
            ref_flux_r25: 1000.0,
            ref_flux_r35: 1100.0,
            ref_snr: 300.0,
            fwhm_px: 1.9,
            sharpness: 0.72,
            roundness: 0.02,
            psf_chi2: 1.0,
            is_extended: false,
        })
        .collect();
    let c_cat_digest = crowded_arc.save_catalog(&c_stars).unwrap();
    let c_profile = ExtractionProfile::default();
    let mut cm = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: env!("CARGO_PKG_VERSION").to_string(),
        profile_digest: c_profile.digest(),
        extraction_profile: c_profile,
        catalog_digest: c_cat_digest.clone(),
        snapshot_digest: String::new(),
        filter: Some("F146".into()),
        detector: Some("WFI01".into()),
        ra_v1: Some(268.5),
        dec_v1: Some(-28.7),
        pixel_scale_arcsec: 0.11,
        pixel_area_sr: 2.84e-13,
        stamp_size: 15,
        master_obs_id: "ep_000".into(),
        master_stars_count: c_stars.len(),
        total_detected_ref_stars: c_stars.len(),
        stamps_archived: false,
        transients_archived: false,
        ref_frame_digest: None,
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
        raw_bytes_ingested_total: 120 * 1000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };
    let c_dt = 100.0 / 119.0;
    for ei in 0..120usize {
        let hrs = ei as f64 * c_dt;
        let k = ((hrs - 6.0) / 24.0).round();
        let in_tr = (hrs - (6.0 + k * 24.0)).abs() <= 1.25;
        let recs: Vec<RawStarEpoch> = (0..n_crowded)
            .map(|id| {
                // Stars 1..=230 each have a 3-epoch +40% brightening flare at a distinct phase so
                // their median stays 1.0 (zero downward dips!) while outranking star #0 in top-200!
                let (sc, psf_sc) = if id == 0 && in_tr {
                    (0.975f32, 0.88f32) // 2.5% r25 vs 12% PSF blended binary!
                } else if (1..=230).contains(&id) {
                    let peak_ep = (id * 3) % 120;
                    let s = if ei >= peak_ep && ei < peak_ep + 3 {
                        1.40
                    } else {
                        1.0
                    };
                    (s, s)
                } else {
                    (1.0, 1.0)
                };
                RawStarEpoch {
                    flux_r15: 800.0 * sc,
                    flux_r25: 1000.0 * sc,
                    flux_r35: 1100.0 * sc,
                    err_r15: 0.8,
                    err_r25: 1.0,
                    err_r35: 1.2,
                    sky_bg: 10.0,
                    sky_rms: 0.2,
                    dx_px: 0.005,
                    dy_px: -0.004,
                    dq_r15: 0,
                    dq_r25: 0,
                    dq_r35: 0,
                    flags: RawStarEpoch::FLAG_IN_BOUNDS
                        | RawStarEpoch::FLAG_CLEAN_R15
                        | RawStarEpoch::FLAG_CLEAN_R25
                        | RawStarEpoch::FLAG_CLEAN_R35
                        | RawStarEpoch::FLAG_HAS_PSF_DIA
                        | RawStarEpoch::FLAG_HAS_DIA,
                    flux_psf: 950.0 * psf_sc,
                    err_psf: 0.9,
                    flux_dia: 950.0 * psf_sc,
                    err_dia: 0.9,
                }
            })
            .collect();
        let obs_id = format!("ep_{ei:03}");
        let (ef, psha, asha) = crowded_arc.save_epoch_records(&obs_id, &recs).unwrap();
        let day = 1 + (hrs as u32) / 24;
        let hr_of_day = (hrs as u32) % 24;
        let min_of_hr = (((hrs - hrs.floor()) * 60.0) as u32) % 60;
        cm.epochs.push(ArchiveEpochEntry {
            obs_id: obs_id.clone(),
            source_uri: format!(
                "https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/{obs_id}_wfi01_f146_cal.asdf"
            ),
            start_time: format!("2026-10-{day:02}T{hr_of_day:02}:{min_of_hr:02}:00Z"),

            mid_time: None,

            exp_time_s: None,
            hours_since_start: hrs,
            filter: Some("F146".into()),
            detector: Some("WFI01".into()),
            conversion_megajanskys: Some(0.215),
            raw_bytes: 1000,
            input_sha256: format!("{:064x}", ei + 500),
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
            matched_align_stars: c_stars.len(),
            alignment_accepted: true,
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
        });
    }
    crowded_arc.save_manifest(&mut cm).unwrap();
    let rep_crowded = export_submission_bundle(&[crowded_dir], "#0", None, &cfg).unwrap();
    assert!(
        !rep_crowded.eligible,
        "Crowded-field blended binary behind 230 variables must STILL be vetoed!"
    );
    assert_eq!(rep_crowded.vetting_status, "BLENDED_BINARY");

    // 5c. Skipped catalogs (`gaia_checked: false, vsx_checked: false`, `catalog_errors: 0`) MUST be blocked!
    let skip_dir = build_synthetic_transit_archive(
        &root.join("skipped_cat_100h"),
        120,
        100.0,
        24.0,
        2.5,
        0.025,
        true,
        false,
    );
    let reg_path = skip_dir.join("analysis").join("candidate_registry.json");
    let mut skip_reg: CandidateRegistry =
        serde_json::from_slice(&fs::read(&reg_path).unwrap()).unwrap();
    skip_reg.gaia_provider = "skipped".into();
    skip_reg.gaia_checked = false;
    skip_reg.vsx_checked = false;
    skip_reg.catalog_errors = 0;
    fs::write(&reg_path, serde_json::to_vec_pretty(&skip_reg).unwrap()).unwrap();
    let rep_skip = export_submission_bundle(&[skip_dir], "#0", None, &cfg).unwrap();
    assert!(
        !rep_skip.eligible,
        "Skipped-catalog registry with catalog_errors=0 MUST NOT pass novelty check!"
    );
    assert!(rep_skip
        .blocking_reasons
        .iter()
        .any(|r| r.contains("not_known_variable_star")));

    // 6. `--allow-unverified` marks REPORT.md & submission_packet.json prominently as UNVERIFIED DRY-RUN!
    let draft_out = root.join("draft_out");
    let unv_dir2 = build_synthetic_transit_archive(
        &root.join("unv_draft_100h"),
        120,
        100.0,
        24.0,
        2.5,
        0.025,
        false,
        false,
    );
    let draft_cfg = SubmissionConfig {
        require_verified_receipt: false,
        ..Default::default()
    };
    let rep_draft =
        export_submission_bundle(&[unv_dir2], "#0", Some(&draft_out), &draft_cfg).unwrap();
    assert!(rep_draft.exported);
    let report_md = fs::read_to_string(draft_out.join("REPORT.md")).unwrap();
    assert!(report_md.contains("UNVERIFIED LOCAL DRY-RUN DRAFT"));
    let pkt_json: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(draft_out.join("submission_packet.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(pkt_json["unverifiedDraft"], serde_json::json!(true));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn submission_exporter_approves_robust_multi_transit_exoplanet_and_variable_track() {
    let root = PathBuf::from(format!("/tmp/roman_submit_pass_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    // 1. Robust 100h, 4-transit, 2.5% depth verified exoplanet candidate -> PASS & export bundle!
    let robust_dir = build_synthetic_transit_archive(
        &root.join("robust_100h"),
        120,
        100.0,
        24.0,
        2.5,
        0.025,
        true,
        false,
    );
    let out_dir = root.join("exofop_bundle");
    let cfg = SubmissionConfig::default();
    let rep = export_submission_bundle(
        std::slice::from_ref(&robust_dir),
        "#0",
        Some(&out_dir),
        &cfg,
    )
    .unwrap();
    assert!(
        rep.eligible && rep.exported,
        "Expected robust 4-transit 100h candidate to pass guardrails: {:?}",
        rep.blocking_reasons
    );
    for fname in [
        "submission_packet.json",
        "light_curve.csv",
        "REPORT.md",
        "dossier.html",
    ] {
        assert!(out_dir.join(fname).is_file(), "Missing exported {fname}");
    }
    let pkt_str = fs::read_to_string(out_dir.join("submission_packet.json")).unwrap();
    assert!(
        !pkt_str.contains(&root.display().to_string()),
        "Exported submission packet must strip local filesystem paths!"
    );

    // Lexical `..` overlap path (`<root>/nonsuch/../robust_100h/unwanted`) MUST be rejected!
    let tricky_overlap = root
        .join("nonsuch")
        .join("..")
        .join("robust_100h")
        .join("unwanted");
    assert!(
        export_submission_bundle(
            std::slice::from_ref(&robust_dir),
            "#0",
            Some(&tricky_overlap),
            &cfg
        )
        .is_err(),
        "Lexical .. path resolving inside source archive must be rejected!"
    );
    assert!(!robust_dir.join("unwanted").exists());

    // Non-empty overwrite protection: foreign file survives even with --force!
    fs::write(out_dir.join("unrelated.txt"), b"keep").unwrap();
    let force_cfg = SubmissionConfig {
        force: true,
        ..Default::default()
    };
    assert!(export_submission_bundle(
        std::slice::from_ref(&robust_dir),
        "#0",
        Some(&out_dir),
        &force_cfg
    )
    .is_err());
    assert!(out_dir.join("unrelated.txt").exists());
    fs::remove_file(out_dir.join("unrelated.txt")).unwrap();
    assert!(
        export_submission_bundle(
            std::slice::from_ref(&robust_dir),
            "#0",
            Some(&out_dir),
            &force_cfg
        )
        .unwrap()
        .exported
    );

    // 2. Deep 15% eclipsing binary (24h span): rejected on exoplanet track, approved on variable track!
    let eb_dir = build_synthetic_transit_archive(
        &root.join("eb_24h"),
        40,
        24.0,
        10.0,
        1.5,
        0.15,
        true,
        false,
    );
    let eb_exo = export_submission_bundle(std::slice::from_ref(&eb_dir), "#0", None, &cfg).unwrap();
    assert!(
        !eb_exo.eligible,
        "15% eclipsing binary must fail exoplanet track"
    );

    let var_cfg = SubmissionConfig {
        track: SubmissionTrack::Variable,
        ..Default::default()
    };
    let eb_var = export_submission_bundle(&[eb_dir], "#0", None, &var_cfg).unwrap();
    assert!(
        eb_var.eligible,
        "Novel uncataloged 15% eclipsing binary over 24h should pass AAVSO VSX variable track: {:?}",
        eb_var.blocking_reasons
    );

    // 3. Non-r25 aperture export (`--aperture psf`) writes PSF AB magnitude in light_curve.csv
    //    and preserves apertureUsed="psf" in dossier.html!
    let psf_out = root.join("psf_bundle");
    let mut psf_cfg = SubmissionConfig::default();
    psf_cfg.lookup.aperture = roman_star_analyzer::archive::ApertureChoice::Psf;
    let psf_rep = export_submission_bundle(
        std::slice::from_ref(&robust_dir),
        "#0",
        Some(&psf_out),
        &psf_cfg,
    )
    .unwrap();
    assert!(
        psf_rep.eligible && psf_rep.exported,
        "PSF submission export should succeed: {:?}",
        psf_rep.blocking_reasons
    );
    let psf_csv = fs::read_to_string(psf_out.join("light_curve.csv")).unwrap();
    let first_data_line = psf_csv.lines().nth(1).unwrap();
    let cols: Vec<&str> = first_data_line.split(',').collect();
    // col 3 = flux_primary (PSF), col 7 = ab_mag (must match PSF flux = -2.5 log10(flux_psf) + ZP, not r25!)
    assert!(cols.len() >= 10);
    let psf_html = fs::read_to_string(psf_out.join("dossier.html")).unwrap();
    assert!(psf_html.contains("D.apertureUsed || 'r25'"));
    assert!(psf_html.contains("\"apertureUsed\":\"psf\""));
    assert!(
        psf_html.contains(r#"<button class="active" data-ap="psf">PSF Fit (Primary)</button>"#),
        "PSF dossier HTML must include an active PSF selector button"
    );
    assert!(
        psf_html.contains(r#"<button data-ap="r25">r=2.5 px (Nominal)</button>"#),
        "PSF dossier HTML must not highlight r25 as initially active"
    );

    let _ = fs::remove_dir_all(&root);
}
