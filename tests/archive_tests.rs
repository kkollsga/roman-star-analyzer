use roman_star_analyzer::archive::{
    decode_epoch_records, decode_stamp_cube, encode_epoch_records_v2, encode_stamp_cube,
    f16_bits_to_f32, f32_to_f16_bits, merge_archives, ApertureChoice, ArchiveEpochEntry,
    ArchiveManifest, ArchiveStar, ExtractionProfile, RawStarEpoch, RomanArchive,
    ARCHIVE_SCHEMA_VERSION,
};
use roman_star_analyzer::timeseries::{reanalyze_archive, Affine2D, ReanalyzeConfig, STAMP_SIZE};
use std::fs;
use std::path::{Path, PathBuf};

fn clean_flags() -> u32 {
    RawStarEpoch::FLAG_IN_BOUNDS
        | RawStarEpoch::FLAG_CLEAN_R15
        | RawStarEpoch::FLAG_CLEAN_R25
        | RawStarEpoch::FLAG_CLEAN_R35
}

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
    let clamped = f16_bits_to_f32(f32_to_f16_bits(120_000.0));
    assert!(clamped.is_finite() && clamped >= 65_000.0);
}

#[test]
fn rce2_and_rcs1_lz4_roundtrip_and_bounds_protection() {
    let recs: Vec<RawStarEpoch> = (0..128)
        .map(|i| RawStarEpoch {
            flux_r15: 800.0 + i as f32,
            flux_r25: 1000.0 + i as f32 * 1.5,
            flux_r35: 1080.0 + i as f32 * 1.6,
            err_r15: 2.5,
            err_r25: 3.25,
            err_r35: 4.1,
            sky_bg: 14.5,
            sky_rms: 0.42,
            dx_px: (i as f32 - 64.0) * 0.002,
            dy_px: (64.0 - i as f32) * 0.001,
            dq_r15: 0,
            dq_r25: if i == 5 { 0x04 } else { 0 },
            dq_r35: if i == 5 { 0x04 } else { 0 },
            flags: clean_flags(),
            ..Default::default()
        })
        .collect();

    let (encoded, sha) = encode_epoch_records_v2(&recs);
    assert_eq!(sha.len(), 64);
    let decoded = decode_epoch_records(&encoded).expect("decode RCE2");
    assert_eq!(decoded.len(), recs.len());
    for (a, b) in recs.iter().zip(decoded.iter()) {
        assert_eq!(a.flux_r15, b.flux_r15);
        assert_eq!(a.err_r15, b.err_r15);
        assert_eq!(a.err_r35, b.err_r35);
        assert_eq!(a.sky_rms, b.sky_rms);
        assert_eq!(a.dq_r25, b.dq_r25);
        assert_eq!(a.flags, b.flags);
    }

    // Tampered declared LZ4 size (decompression bomb) must fail BEFORE allocating!
    let mut bomb = encoded.clone();
    bomb[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(decode_epoch_records(&bomb).is_err());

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
fn archive_rejects_path_traversal_and_absolute_paths() {
    let dir = PathBuf::from(format!("/tmp/roman_sec_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let arc = RomanArchive::open_or_create(&dir).unwrap();
    assert!(arc.resolve_safe_rel("../etc/passwd").is_err());
    assert!(arc.resolve_safe_rel("/etc/passwd").is_err());
    assert!(arc.resolve_safe_rel("epochs/../../evil.rce2").is_err());
    assert!(arc.resolve_safe_rel("epochs/ok.rce2.lz4").is_ok());
    let _ = fs::remove_dir_all(&dir);
}

fn build_synthetic_shard(
    dir: &Path,
    catalog: &[ArchiveStar],
    epoch_indices: &[usize],
    tamper_ep: Option<usize>,
) -> RomanArchive {
    let _ = fs::remove_dir_all(dir);
    let archive = RomanArchive::open_or_create(dir).expect("create shard");
    let cat_digest = archive.save_catalog(catalog).expect("save catalog");
    let profile = ExtractionProfile::default();
    let profile_digest = profile.digest();

    let mut manifest = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: env!("CARGO_PKG_VERSION").to_string(),
        extraction_profile: profile,
        profile_digest,
        catalog_digest: cat_digest,
        snapshot_digest: String::new(),
        filter: Some("F146".to_string()),
        detector: Some("WFI01".to_string()),
        ra_v1: Some(268.0),
        dec_v1: Some(-29.0),
        pixel_scale_arcsec: 0.11,
        pixel_area_sr: (0.11f64 / 3600.0).to_radians().powi(2),
        stamp_size: STAMP_SIZE,
        master_obs_id: "sim_ep_000".to_string(),
        master_stars_count: catalog.len(),
        total_detected_ref_stars: catalog.len(),
        stamps_archived: true,
        transients_archived: false,
        ref_frame_digest: None,
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
        raw_bytes_ingested_total: (epoch_indices.len() as u64) * 200_000_000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };

    let center_px = (STAMP_SIZE / 2) * STAMP_SIZE + (STAMP_SIZE / 2);
    for &ei in epoch_indices {
        let zp_true = 1.0 + 0.04 * ((ei as f32) * 0.4).sin();
        let in_transit = (8..=10).contains(&ei);

        let mut recs = Vec::with_capacity(catalog.len());
        let mut stamps = Vec::with_capacity(catalog.len());
        for si in 0..catalog.len() {
            let mut mult = if si == 0 && in_transit { 0.975 } else { 1.0 };
            if tamper_ep == Some(ei) && si == 1 {
                mult = 0.5;
            }
            // Also inject a DQ-flagged dropout on Star #2 at epoch 5..=6 to verify it is ignored!
            let is_dq_bad = si == 2 && (5..=6).contains(&ei);
            if is_dq_bad {
                mult = 0.25;
            }
            let raw_scale = mult / zp_true;
            let flags = if is_dq_bad {
                RawStarEpoch::FLAG_IN_BOUNDS
            } else {
                clean_flags()
            };
            recs.push(RawStarEpoch {
                flux_r15: 1600.0 * raw_scale,
                flux_r25: 2000.0 * raw_scale,
                flux_r35: 2100.0 * raw_scale,
                err_r15: 3.5 / zp_true,
                err_r25: 4.0 / zp_true,
                err_r35: 4.5 / zp_true,
                sky_bg: 10.0,
                sky_rms: 0.5,
                dx_px: 0.02,
                dy_px: -0.01,
                dq_r15: if is_dq_bad { 1 } else { 0 },
                dq_r25: if is_dq_bad { 1 } else { 0 },
                dq_r35: if is_dq_bad { 1 } else { 0 },
                flags,
                ..Default::default()
            });
            let mut st = vec![0.0f32; STAMP_SIZE * STAMP_SIZE];
            st[center_px] = 500.0 * raw_scale;
            stamps.push(st);
        }

        let obs_id = format!("sim_ep_{ei:03}");
        let (epoch_file, payload_sha256, artifact_sha256) =
            archive.save_epoch_records(&obs_id, &recs).unwrap();
        let (stamp_file, stamp_sha256) = archive
            .save_epoch_stamps(&obs_id, STAMP_SIZE, &stamps)
            .unwrap();
        manifest.epochs.push(ArchiveEpochEntry {
            obs_id,
            source_uri: format!("s3://mock/{ei}.asdf"),
            start_time: format!("2027-03-01T{:02}:00:00", ei),

            mid_time: None,

            exp_time_s: None,
            hours_since_start: ei as f64,
            filter: Some("F146".to_string()),
            detector: Some("WFI01".to_string()),
            conversion_megajanskys: Some(0.215),
            raw_bytes: 200_000_000,
            input_sha256: format!("{ei:064x}"),
            input_etag: Some(format!("etag-{ei}")),
            input_version_id: Some(format!("ver-{ei}")),
            epoch_file,
            payload_sha256,
            artifact_sha256,
            stamp_file: Some(stamp_file),
            stamp_sha256: Some(stamp_sha256),
            transient_file: None,
            transient_sha256: None,
            transient_count: None,
            affine: Affine2D::identity(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.05,
            matched_align_stars: 40,
            alignment_accepted: true,
            global_sky_bg: 10.0,
            zeropoint_r25_est: zp_true as f64,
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
    archive.save_manifest(&mut manifest).unwrap();
    archive
}

fn synthetic_catalog(n: usize) -> Vec<ArchiveStar> {
    (0..n)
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
        .collect()
}

#[test]
fn offline_reanalyze_switches_apertures_and_recovers_transit() {
    let dir = PathBuf::from(format!("/tmp/roman_archive_v2_{}", std::process::id()));
    let cat = synthetic_catalog(40);
    let epochs: Vec<usize> = (0..16).collect();
    let archive = build_synthetic_shard(&dir, &cat, &epochs, None);

    let val = archive.validate().expect("validate");
    assert!(val.valid, "validation errors: {:?}", val.errors);
    assert_eq!(val.epochs_checked, 16);

    let center_px = (STAMP_SIZE / 2) * STAMP_SIZE + (STAMP_SIZE / 2);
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
            write_outputs: true,
            force_include_star_id: None,
            detrend: false,
        };
        let (summary, packets) = reanalyze_archive(&archive, &cfg).expect("reanalyze");
        assert_eq!(summary.aperture_used, ap.as_str());
        assert!(summary.median_quiet_rms_pct < 0.05);
        assert!(!packets.is_empty());
        // Star #0 has the true 2.5% transit; Star #2 (DQ-flagged dropout) must NOT be flagged!
        assert_eq!(packets[0].star_id, 0);
        assert!(packets.iter().all(|p| p.star_id != 2));
        assert_eq!(packets[0].classification, "transit_candidate");
        assert!(packets[0].stamp_diff[center_px] < -5.0);
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn merge_is_commutative_idempotent_and_quarantines_conflicts() {
    let pid = std::process::id();
    let cat = synthetic_catalog(30);
    let shard_a = PathBuf::from(format!("/tmp/roman_merge_a_{pid}"));
    let shard_b = PathBuf::from(format!("/tmp/roman_merge_b_{pid}"));
    let shard_bad = PathBuf::from(format!("/tmp/roman_merge_bad_{pid}"));
    let shard_other_cat = PathBuf::from(format!("/tmp/roman_merge_other_{pid}"));
    let out_ab = PathBuf::from(format!("/tmp/roman_merge_ab_{pid}"));
    let out_ba = PathBuf::from(format!("/tmp/roman_merge_ba_{pid}"));

    for d in [&out_ab, &out_ba] {
        let _ = fs::remove_dir_all(d);
    }

    build_synthetic_shard(&shard_a, &cat, &[0, 1, 2, 3, 4], None);
    build_synthetic_shard(&shard_b, &cat, &[3, 4, 5, 6, 7], None);
    build_synthetic_shard(&shard_bad, &cat, &[4], Some(4)); // conflicting payload on epoch 4!
    build_synthetic_shard(&shard_other_cat, &synthetic_catalog(25), &[0, 1], None);

    // Commutativity: merge(A, B) == merge(B, A) produces identical snapshot_digest!
    let rep_ab = merge_archives(&out_ab, &[shard_a.clone(), shard_b.clone()]).expect("merge AB");
    let rep_ba = merge_archives(&out_ba, &[shard_b.clone(), shard_a.clone()]).expect("merge BA");
    assert_eq!(rep_ab.total_epochs_after, 8);
    assert_eq!(rep_ab.epochs_deduplicated, 2);
    assert_eq!(rep_ab.snapshot_digest, rep_ba.snapshot_digest);

    // Idempotence: re-merging shard_a adds 0 and deduplicates 5.
    let rep_idem =
        merge_archives(&out_ab, std::slice::from_ref(&shard_a)).expect("idempotent merge");
    assert_eq!(rep_idem.epochs_added, 0);
    assert_eq!(rep_idem.epochs_deduplicated, 5);
    assert_eq!(rep_idem.snapshot_digest, rep_ab.snapshot_digest);

    // Conflict quarantine: conflicting epoch 4 payload is quarantined, NOT overwritten!
    let rep_conf =
        merge_archives(&out_ab, std::slice::from_ref(&shard_bad)).expect("conflict merge");
    assert_eq!(rep_conf.epochs_conflicted, 1);
    assert_eq!(rep_conf.snapshot_digest, rep_ab.snapshot_digest);
    assert!(out_ab.join("conflicts").exists());

    // Mismatched catalog_digest must be rejected!
    assert!(merge_archives(&out_ab, std::slice::from_ref(&shard_other_cat)).is_err());

    for d in [
        &shard_a,
        &shard_b,
        &shard_bad,
        &shard_other_cat,
        &out_ab,
        &out_ba,
    ] {
        let _ = fs::remove_dir_all(d);
    }
}

#[test]
fn rce3_psf_and_dia_roundtrip() {
    use roman_star_analyzer::archive::{encode_epoch_records_v3, ApertureChoice};
    let recs = vec![RawStarEpoch {
        flux_r15: 800.0,
        flux_r25: 1000.0,
        flux_r35: 1120.0,
        err_r15: 2.1,
        err_r25: 3.0,
        err_r35: 4.0,
        sky_bg: 12.0,
        sky_rms: 0.4,
        dx_px: 0.01,
        dy_px: -0.02,
        dq_r15: 0,
        dq_r25: 0,
        dq_r35: 0,
        flags: clean_flags() | RawStarEpoch::FLAG_HAS_PSF_DIA | RawStarEpoch::FLAG_HAS_DIA,
        flux_psf: 945.5,
        err_psf: 1.85,
        flux_dia: 998.2,
        err_dia: 1.92,
    }];
    let (enc, sha) = encode_epoch_records_v3(&recs);
    assert_eq!(&enc[0..4], b"RCE3");
    assert_eq!(sha.len(), 64);
    let dec = decode_epoch_records(&enc).expect("decode RCE3");
    assert_eq!(dec.len(), 1);
    assert!(dec[0].has_psf_dia());
    assert!(dec[0].has_dia());
    assert!((dec[0].flux(ApertureChoice::Psf) - 945.5).abs() < 1e-4);
    assert!((dec[0].flux(ApertureChoice::Dia) - 998.2).abs() < 1e-4);
    assert!((dec[0].flux_err(ApertureChoice::Psf) - 1.85).abs() < 1e-4);
    assert!((dec[0].flux_err(ApertureChoice::Dia) - 1.92).abs() < 1e-4);

    // Without FLAG_HAS_DIA, an RCE3 record must NEVER silently substitute PSF for DIA!
    let mut no_dia = recs[0];
    no_dia.flags = clean_flags() | RawStarEpoch::FLAG_HAS_PSF_DIA;
    assert!(!no_dia.has_dia());
    assert!(!no_dia.dq_clean(ApertureChoice::Dia));
    assert_eq!(no_dia.flux(ApertureChoice::Dia), 0.0);
}

#[test]
fn rce3_identical_exposures_produce_zero_scatter_across_all_modes() {
    // Regression test for Astra P0.1 & P0.2: two byte-identical RCE3 exposures MUST yield
    // zp = 1.0000, 0.00% scatter, and 0 variable candidates across r15, r25, r35, psf, and dia!
    use roman_star_analyzer::archive::ApertureChoice;
    let dir = PathBuf::from(format!("/tmp/roman_rce3_null_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let archive = RomanArchive::open_or_create(&dir).expect("create null archive");

    let n_stars = 40usize;
    let catalog: Vec<ArchiveStar> = (0..n_stars)
        .map(|id| ArchiveStar {
            id,
            x_ref: 100.0 + id as f64 * 40.0,
            y_ref: 200.0 + (id % 5) as f64 * 60.0,
            ra_deg: Some(268.5 + id as f64 * 0.001),
            dec_deg: Some(-28.7),
            ref_flux_r15: 800.0 + id as f32 * 10.0,
            ref_flux_r25: 1000.0 + id as f32 * 12.0,
            ref_flux_r35: 1120.0 + id as f32 * 13.0,
            ref_snr: 80.0,
            fwhm_px: 1.85,
            sharpness: 0.7,
            roundness: 0.02,
            psf_chi2: 1.0,
            is_extended: false,
        })
        .collect();
    let cat_digest = archive.save_catalog(&catalog).unwrap();
    let profile = ExtractionProfile::default();

    // Deliberately make Gaussian `flux_psf` differ by ~15% from aperture `flux_r25` (just like real Roman frames!)
    let recs: Vec<RawStarEpoch> = catalog
        .iter()
        .map(|s| RawStarEpoch {
            flux_r15: s.ref_flux_r15,
            flux_r25: s.ref_flux_r25,
            flux_r35: s.ref_flux_r35,
            err_r15: 2.0,
            err_r25: 2.8,
            err_r35: 3.6,
            sky_bg: 10.0,
            sky_rms: 0.4,
            dx_px: 0.01,
            dy_px: -0.01,
            dq_r15: 0,
            dq_r25: 0,
            dq_r35: 0,
            flags: clean_flags() | RawStarEpoch::FLAG_HAS_PSF_DIA | RawStarEpoch::FLAG_HAS_DIA,
            flux_psf: s.ref_flux_r25 * 0.86,
            err_psf: 1.9,
            flux_dia: s.ref_flux_r25 * 0.86,
            err_dia: 2.1,
        })
        .collect();

    let mut epochs = Vec::new();
    for ei in 0..2usize {
        let obs_id = format!("identical_ep_{ei:02}");
        let (epoch_file, payload_sha256, artifact_sha256) =
            archive.save_epoch_records(&obs_id, &recs).unwrap();
        epochs.push(ArchiveEpochEntry {
            obs_id,
            source_uri: "synthetic://identical".into(),
            start_time: format!("2026-09-20T0{ei}:00:00Z"),

            mid_time: None,

            exp_time_s: None,
            hours_since_start: ei as f64,
            filter: Some("F146".into()),
            detector: Some("WFI01".into()),
            conversion_megajanskys: Some(0.215),
            raw_bytes: 1_000_000,
            input_sha256: "aa".repeat(32),
            input_etag: None,
            input_version_id: None,
            epoch_file,
            payload_sha256,
            artifact_sha256,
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
            matched_align_stars: n_stars,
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

    let mut manifest = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: env!("CARGO_PKG_VERSION").to_string(),
        profile_digest: profile.digest(),
        extraction_profile: profile,
        catalog_digest: cat_digest,
        snapshot_digest: String::new(),
        filter: Some("F146".into()),
        detector: Some("WFI01".into()),
        ra_v1: Some(268.5),
        dec_v1: Some(-28.7),
        pixel_scale_arcsec: 0.11,
        pixel_area_sr: 2.84e-13,
        stamp_size: STAMP_SIZE,
        master_obs_id: "identical_ep_00".into(),
        master_stars_count: n_stars,
        total_detected_ref_stars: n_stars,
        stamps_archived: false,
        transients_archived: false,
        ref_frame_digest: None,
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
        raw_bytes_ingested_total: 2_000_000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs,
    };
    archive.save_manifest(&mut manifest).unwrap();
    assert!(
        archive.validate().unwrap().valid,
        "RCE3 archive must validate cleanly"
    );

    for ap in [
        ApertureChoice::R15,
        ApertureChoice::R25,
        ApertureChoice::R35,
        ApertureChoice::Psf,
        ApertureChoice::Dia,
    ] {
        let cfg = ReanalyzeConfig {
            aperture: ap,
            ..Default::default()
        };
        let (summary, packets) = reanalyze_archive(&archive, &cfg).unwrap();
        assert_eq!(
            summary.median_quiet_rms_pct, 0.0,
            "Mode {:?} produced non-zero scatter {}% on identical exposures!",
            ap, summary.median_quiet_rms_pct
        );
        assert_eq!(
            summary.variable_candidates_found, 0,
            "Mode {:?} produced {} false variables on identical exposures!",
            ap, summary.variable_candidates_found
        );
        assert_eq!(packets.len(), 0);
        assert!(
            (summary.epochs[1].zeropoint_scale - 1.0).abs() < 1e-4,
            "Mode {:?} zeropoint drifted to {} on identical exposures!",
            ap,
            summary.epochs[1].zeropoint_scale
        );
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn dia_lanczos3_subpixel_dither_accuracy_and_explicit_flag() {
    // Reproduces Astra's exact noiseless subpixel dither stress test:
    // 50 isolated Gaussian stars, 10% scale change, background jump 10 -> 38, 0.25 px & 0.50 px dithers!
    use roman_star_analyzer::archive::ApertureChoice;
    use roman_star_analyzer::timeseries::extract_multi_aperture_epoch;

    let w = 260usize;
    let h = 260usize;
    let valid = vec![1u8; w * h];
    let mut catalog = Vec::new();
    let mut stars_true = Vec::new();
    for iy in 0..5usize {
        for ix in 0..10usize {
            let id = iy * 10 + ix;
            let x = 22.0 + ix as f64 * 24.0 + (id % 4) as f64 * 0.17;
            let y = 22.0 + iy as f64 * 46.0 + ((id * 3) % 4) as f64 * 0.19;
            let fwhm = 2.0 + (id % 3) as f64 * 0.25;
            let amp = 400.0 + id as f64 * 15.0;
            stars_true.push((x, y, fwhm / 2.35482, amp));
            catalog.push(ArchiveStar {
                id,
                x_ref: x,
                y_ref: y,
                ra_deg: None,
                dec_deg: None,
                ref_flux_r15: 500.0,
                ref_flux_r25: 800.0,
                ref_flux_r35: 900.0,
                ref_snr: 100.0,
                fwhm_px: fwhm as f32,
                sharpness: 0.7,
                roundness: 0.0,
                psf_chi2: 1.0,
                is_extended: false,
            });
        }
    }

    let render = |dx: f64, dy: f64, scale: f64, bg: f32| -> Vec<f32> {
        let mut img = vec![bg; w * h];
        for &(sx, sy, sig, amp) in &stars_true {
            let tx = sx + dx;
            let ty = sy + dy;
            let inv2 = 1.0 / (2.0 * sig * sig);
            let x0 = (tx.floor() as isize - 9).max(0) as usize;
            let x1 = (tx.ceil() as isize + 9).min(w as isize - 1) as usize;
            let y0 = (ty.floor() as isize - 9).max(0) as usize;
            let y1 = (ty.ceil() as isize + 9).min(h as isize - 1) as usize;
            for py in y0..=y1 {
                let ddy = py as f64 - ty;
                for px in x0..=x1 {
                    let ddx = px as f64 - tx;
                    img[py * w + px] +=
                        (scale * amp * (-(ddx * ddx + ddy * ddy) * inv2).exp()) as f32;
                }
            }
        }
        img
    };

    let ref_img = render(0.0, 0.0, 1.0, 10.0);
    let (ref_obs, _) = extract_multi_aperture_epoch(
        &ref_img,
        &valid,
        None,
        None,
        w,
        h,
        10.0,
        &catalog,
        Affine2D::identity(),
        None,
        false,
    );
    // Without ref_frame, FLAG_HAS_DIA MUST be unset and flux_dia == 0.0!
    assert!(ref_obs
        .iter()
        .all(|r| !r.has_dia() && r.flux(ApertureChoice::Dia) == 0.0));

    let ref_bgs: Vec<f32> = ref_obs.iter().map(|r| r.sky_bg).collect();
    let ref_psf: Vec<f32> = ref_obs.iter().map(|r| r.flux_psf).collect();

    for dither in [0.0f64, 0.25, 0.50] {
        let ep_img = render(dither, dither, 1.10, 38.0);
        let aff = Affine2D {
            a0: dither,
            a1: 1.0,
            a2: 0.0,
            b0: dither,
            b1: 0.0,
            b2: 1.0,
        };
        let (ep_obs, _) = extract_multi_aperture_epoch(
            &ep_img,
            &valid,
            None,
            None,
            w,
            h,
            38.0,
            &catalog,
            aff,
            Some((&ref_img, &valid, &ref_bgs, &ref_psf)),
            false,
        );
        assert!(ep_obs.iter().all(|r| r.has_dia()));
        let mut rel_errs: Vec<f64> = ep_obs
            .iter()
            .zip(ref_psf.iter())
            .map(|(r, &f0)| ((r.flux_dia as f64 - f0 as f64).abs() / f0 as f64) * 100.0)
            .collect();
        rel_errs.sort_by(|a, b| a.total_cmp(b));
        let med_err = rel_errs[rel_errs.len() / 2];
        assert!(
            med_err < 0.35,
            "Lanczos-3 DIA median error at dither={dither}px was {med_err:.3}% (expected < 0.35%)"
        );
    }

    // Narrow-PSF (FWHM 1.35..2.50 px, 100 stars, random subpixel phases) DIA stress test
    // reproducing Astra's LMC narrow-PSF benchmark: 4-basis Alard-Lupton/Bramich kernel
    // must keep worst-case residual well below the previous 11.68% scalar-k_t bias!
    let w2 = 340usize;
    let h2 = 340usize;
    let valid2 = vec![1u8; w2 * h2];
    let mut cat2 = Vec::new();
    let mut stars2 = Vec::new();
    for iy in 0..10usize {
        for ix in 0..10usize {
            let id = iy * 10 + ix;
            let x = 24.0 + ix as f64 * 30.0 + ((id * 17) % 11) as f64 * 0.085;
            let y = 24.0 + iy as f64 * 30.0 + ((id * 29) % 11) as f64 * 0.085;
            let fwhm = 1.35 + (id % 10) as f64 * 0.125; // 1.35..2.475 px
            let amp = 450.0 + (id % 7) as f64 * 45.0;
            stars2.push((x, y, fwhm / 2.35482, amp));
            cat2.push(ArchiveStar {
                id,
                x_ref: x,
                y_ref: y,
                ra_deg: None,
                dec_deg: None,
                ref_flux_r15: 500.0,
                ref_flux_r25: 800.0,
                ref_flux_r35: 900.0,
                ref_snr: 100.0,
                fwhm_px: fwhm as f32,
                sharpness: 0.7,
                roundness: 0.0,
                psf_chi2: 1.0,
                is_extended: false,
            });
        }
    }
    let render2 = |dx: f64, dy: f64, scale: f64, bg: f32| -> Vec<f32> {
        let mut img = vec![bg; w2 * h2];
        for &(sx, sy, sig, amp) in &stars2 {
            let tx = sx + dx;
            let ty = sy + dy;
            let inv2 = 1.0 / (2.0 * sig * sig);
            let x0 = (tx.floor() as isize - 8).max(0) as usize;
            let x1 = (tx.ceil() as isize + 8).min(w2 as isize - 1) as usize;
            let y0 = (ty.floor() as isize - 8).max(0) as usize;
            let y1 = (ty.ceil() as isize + 8).min(h2 as isize - 1) as usize;
            for py in y0..=y1 {
                let ddy = py as f64 - ty;
                for px in x0..=x1 {
                    let ddx = px as f64 - tx;
                    img[py * w2 + px] +=
                        (scale * amp * (-(ddx * ddx + ddy * ddy) * inv2).exp()) as f32;
                }
            }
        }
        img
    };
    let ref2 = render2(0.0, 0.0, 1.0, 10.0);
    let (ref2_obs, _) = extract_multi_aperture_epoch(
        &ref2,
        &valid2,
        None,
        None,
        w2,
        h2,
        10.0,
        &cat2,
        Affine2D::identity(),
        None,
        false,
    );
    let ref2_bgs: Vec<f32> = ref2_obs.iter().map(|r| r.sky_bg).collect();
    let ref2_psf: Vec<f32> = ref2_obs.iter().map(|r| r.flux_psf).collect();
    for dither in [0.25f64, 0.50] {
        let ep2 = render2(dither, dither, 1.10, 38.0);
        let aff = Affine2D {
            a0: dither,
            a1: 1.0,
            a2: 0.0,
            b0: dither,
            b1: 0.0,
            b2: 1.0,
        };
        let (ep2_obs, _) = extract_multi_aperture_epoch(
            &ep2,
            &valid2,
            None,
            None,
            w2,
            h2,
            38.0,
            &cat2,
            aff,
            Some((&ref2, &valid2, &ref2_bgs, &ref2_psf)),
            false,
        );
        let mut errs: Vec<f64> = ep2_obs
            .iter()
            .zip(ref2_psf.iter())
            .map(|(r, &f0)| ((r.flux_dia as f64 - f0 as f64).abs() / f0 as f64) * 100.0)
            .collect();
        errs.sort_by(|a, b| a.total_cmp(b));
        let med = errs[errs.len() / 2];
        let worst = *errs.last().unwrap();
        assert!(
            med < 0.85 && worst < 3.0,
            "v4 4-basis DIA narrow-PSF (1.35..2.5px) at dither={dither}: median={med:.3}%, worst={worst:.3}%"
        );
    }
}

#[test]
fn cleanup_archive_scratch_removes_temp_dirs_and_preserves_shards() {
    use roman_star_analyzer::timeseries::cleanup_archive_scratch;
    let dir = PathBuf::from(format!("/tmp/roman_cleanup_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let tmp_sub = dir.join("_stream_tmp_99999");
    fs::create_dir_all(&tmp_sub).unwrap();
    fs::write(tmp_sub.join("epoch_0000.asdf"), vec![42u8; 4096]).unwrap();
    fs::write(dir.join("leftover.hdr"), b"ETag: abc").unwrap();
    fs::write(dir.join("manifest.json"), b"{}").unwrap();

    let freed = cleanup_archive_scratch(&dir).unwrap();
    assert!(freed >= 4096, "Expected >= 4096 bytes freed, got {freed}");
    assert!(!tmp_sub.exists(), "Temp staging dir must be removed");
    assert!(
        !dir.join("leftover.hdr").exists(),
        "Stray .hdr must be removed"
    );
    assert!(
        dir.join("manifest.json").exists(),
        "Archive manifest must be preserved!"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reanalyze_separate_queues_and_epoch_systematics_veto() {
    // 1. Separate shallow-transit queue test:
    //    80 stars: stars 0..15 are deep 35% eclipsing binaries, star 15 is a clean shallow 1.8%
    //    transit on epochs 12..=14, stars 16..80 are quiet. With `top_candidates = 12`, star 15
    //    MUST survive in the top 12 Proof Packets via the dedicated shallow-transit queue!
    let n_stars = 80usize;
    let n_epochs = 24usize;
    let catalog: Vec<ArchiveStar> = (0..n_stars)
        .map(|i| ArchiveStar {
            id: i,
            x_ref: 60.0 + (i % 10) as f64 * 120.0,
            y_ref: 60.0 + (i / 10) as f64 * 120.0,
            ra_deg: Some(268.0 + i as f64 * 0.001),
            dec_deg: Some(-29.0 - i as f64 * 0.001),
            ref_flux_r15: 1600.0,
            ref_flux_r25: 2000.0,
            ref_flux_r35: 2100.0,
            ref_snr: 180.0,
            fwhm_px: 2.1,
            sharpness: 0.72,
            roundness: 0.01,
            psf_chi2: 1.0,
            is_extended: false,
        })
        .collect();

    let dir_q = PathBuf::from(format!("/tmp/roman_queue_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir_q);
    let arc_q = RomanArchive::open_or_create(&dir_q).unwrap();
    let cat_digest = arc_q.save_catalog(&catalog).unwrap();
    let profile = ExtractionProfile::default();
    let mut manifest = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: env!("CARGO_PKG_VERSION").to_string(),
        extraction_profile: profile.clone(),
        profile_digest: profile.digest(),
        catalog_digest: cat_digest,
        snapshot_digest: String::new(),
        filter: Some("F146".to_string()),
        detector: Some("WFI01".to_string()),
        ra_v1: Some(268.0),
        dec_v1: Some(-29.0),
        pixel_scale_arcsec: 0.11,
        pixel_area_sr: (0.11f64 / 3600.0).to_radians().powi(2),
        stamp_size: STAMP_SIZE,
        master_obs_id: "q_ep_000".to_string(),
        master_stars_count: n_stars,
        total_detected_ref_stars: n_stars,
        stamps_archived: false,
        transients_archived: false,
        ref_frame_digest: None,
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
        raw_bytes_ingested_total: 1_000_000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };
    for ei in 0..n_epochs {
        let mut recs = Vec::with_capacity(n_stars);
        for si in 0..n_stars {
            let mult = if si < 15 && (ei == 4 || ei == 5 || ei == 18 || ei == 19) {
                0.65 // deep 35% eclipsing binary
            } else if si == 15 && (12..=14).contains(&ei) {
                0.982 // shallow 1.8% unblended planet transit
            } else if si == 16 && (7..=9).contains(&ei) {
                0.965 // 3.5% in r25 (diluted by bright neighbor!), but 7.5% in r15 -> BLENDED_BINARY
            } else {
                1.0
            };
            let mult_r15 = if si == 16 && (7..=9).contains(&ei) {
                0.925
            } else {
                mult
            };
            recs.push(RawStarEpoch {
                flux_r15: 1600.0 * mult_r15,
                flux_r25: 2000.0 * mult,
                flux_r35: 2100.0 * mult,
                err_r15: 2.0,
                err_r25: 2.5,
                err_r35: 3.0,
                sky_bg: 10.0,
                sky_rms: 0.4,
                dx_px: 0.01,
                dy_px: -0.01,
                flags: clean_flags(),
                ..Default::default()
            });
        }
        let obs_id = format!("q_ep_{ei:03}");
        let (epoch_file, payload_sha256, artifact_sha256) =
            arc_q.save_epoch_records(&obs_id, &recs).unwrap();
        manifest.epochs.push(ArchiveEpochEntry {
            obs_id: obs_id.clone(),
            source_uri: format!("sim://{obs_id}.asdf"),
            start_time: format!("2027-06-01T{:02}:00:00.000", ei),

            mid_time: None,

            exp_time_s: None,
            hours_since_start: ei as f64 * 0.5,
            filter: Some("F146".to_string()),
            detector: Some("WFI01".to_string()),
            conversion_megajanskys: Some(0.215),
            raw_bytes: 100_000,
            input_sha256: format!("{ei:064x}"),
            input_etag: None,
            input_version_id: None,
            epoch_file,
            payload_sha256,
            artifact_sha256,
            stamp_file: None,
            stamp_sha256: None,
            transient_file: None,
            transient_sha256: None,
            transient_count: None,
            affine: Affine2D::identity(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.05,
            matched_align_stars: n_stars,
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
    arc_q.save_manifest(&mut manifest).unwrap();

    let cfg = ReanalyzeConfig {
        aperture: ApertureChoice::R25,
        top_candidates: 12,
        min_chi2_red: 4.0,
        sys_floor_frac: 0.002,
        export_csv: false,
        write_outputs: true,
        force_include_star_id: None,
        detrend: false,
    };
    let (_sum_q, packets_q) = reanalyze_archive(&arc_q, &cfg).expect("reanalyze queue archive");
    let shallow_pkt = packets_q
        .iter()
        .find(|p| p.star_id == 15)
        .expect("Shallow 1.8% transit star #15 MUST survive in top-12 via shallow-transit queue behind 15 deep binaries");
    assert_eq!(shallow_pkt.classification, "transit_candidate");
    assert_eq!(shallow_pkt.vetting_status, "PASS");
    let blended_pkt = packets_q
        .iter()
        .find(|p| p.star_id == 16)
        .expect("Diluted binary #16 should be surfaced and vetoed");
    assert_eq!(
        blended_pkt.vetting_status, "BLENDED_BINARY",
        "Diluted binary with 3.5% r25 depth and 7.5% r15 depth MUST be vetoed as BLENDED_BINARY"
    );
    let _ = fs::remove_dir_all(&dir_q);

    // 2. Chip-wide epoch-systematics veto test:
    //    80 stars where 8 stars (10% >= 3.5% threshold) dip together by 2.2% on epochs 8..=10.
    //    All resulting transit candidates on epochs 8..=10 MUST receive `EPOCH_SYSTEMATIC`!
    let dir_s = PathBuf::from(format!("/tmp/roman_sys_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir_s);
    let arc_s = RomanArchive::open_or_create(&dir_s).unwrap();
    let cat_digest_s = arc_s.save_catalog(&catalog).unwrap();
    let mut manifest_s = manifest.clone();
    manifest_s.catalog_digest = cat_digest_s;
    manifest_s.epochs.clear();
    for ei in 0..n_epochs {
        let mut recs = Vec::with_capacity(n_stars);
        for si in 0..n_stars {
            let mult = if si < 8 && (8..=10).contains(&ei) {
                0.978 // 8/80 = 10% chip-wide systematic dip on epochs 8..=10
            } else {
                1.0
            };
            recs.push(RawStarEpoch {
                flux_r15: 1600.0 * mult,
                flux_r25: 2000.0 * mult,
                flux_r35: 2100.0 * mult,
                err_r15: 2.0,
                err_r25: 2.5,
                err_r35: 3.0,
                sky_bg: 10.0,
                sky_rms: 0.4,
                dx_px: 0.01,
                dy_px: -0.01,
                flags: clean_flags(),
                ..Default::default()
            });
        }
        let obs_id = format!("s_ep_{ei:03}");
        let (epoch_file, payload_sha256, artifact_sha256) =
            arc_s.save_epoch_records(&obs_id, &recs).unwrap();
        manifest_s.epochs.push(ArchiveEpochEntry {
            obs_id: obs_id.clone(),
            source_uri: format!("sim://{obs_id}.asdf"),
            start_time: format!("2027-06-01T{:02}:00:00.000", ei),

            mid_time: None,

            exp_time_s: None,
            hours_since_start: ei as f64 * 0.5,
            filter: Some("F146".to_string()),
            detector: Some("WFI01".to_string()),
            conversion_megajanskys: Some(0.215),
            raw_bytes: 100_000,
            input_sha256: format!("{:064x}", ei + 100),
            input_etag: None,
            input_version_id: None,
            epoch_file,
            payload_sha256,
            artifact_sha256,
            stamp_file: None,
            stamp_sha256: None,
            transient_file: None,
            transient_sha256: None,
            transient_count: None,
            affine: Affine2D::identity(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.05,
            matched_align_stars: n_stars,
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
    arc_s.save_manifest(&mut manifest_s).unwrap();

    let (_sum_s, packets_s) =
        reanalyze_archive(&arc_s, &cfg).expect("reanalyze systematic archive");
    assert!(!packets_s.is_empty());
    assert!(
        packets_s
            .iter()
            .filter(|p| p.classification == "transit_candidate")
            .all(|p| p.vetting_status == "EPOCH_SYSTEMATIC"),
        "All chip-wide systematic transit candidates must be vetoed as EPOCH_SYSTEMATIC, got: {:?}",
        packets_s
            .iter()
            .map(|p| (p.star_id, &p.classification, &p.vetting_status))
            .collect::<Vec<_>>()
    );
    let _ = fs::remove_dir_all(&dir_s);
}

#[test]
fn candidate_stamps_store_populates_isolated_epoch_frames_without_full_rcs1() {
    let dir = PathBuf::from(format!(
        "/tmp/roman_cand_stamps_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let arc = RomanArchive::open_or_create(&dir).unwrap();
    let stars: Vec<ArchiveStar> = (0..10)
        .map(|id| ArchiveStar {
            id,
            x_ref: 50.0 + id as f64 * 40.0,
            y_ref: 50.0 + id as f64 * 25.0,
            ra_deg: Some(268.5 + id as f64 * 0.001),
            dec_deg: Some(-28.7 - id as f64 * 0.001),
            ref_flux_r15: 800.0,
            ref_flux_r25: 1000.0,
            ref_flux_r35: 1100.0,
            ref_snr: 180.0,
            fwhm_px: 1.9,
            sharpness: 0.72,
            roundness: 0.02,
            psf_chi2: 1.0,
            is_extended: false,
        })
        .collect();
    let cat_digest = arc.save_catalog(&stars).unwrap();
    let profile = ExtractionProfile::default();
    let mut manifest = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: env!("CARGO_PKG_VERSION").to_string(),
        profile_digest: profile.digest(),
        extraction_profile: profile,
        catalog_digest: cat_digest,
        snapshot_digest: String::new(),
        filter: Some("F146".into()),
        detector: Some("WFI01".into()),
        ra_v1: Some(268.5),
        dec_v1: Some(-28.7),
        pixel_scale_arcsec: 0.11,
        pixel_area_sr: 2.84e-13,
        stamp_size: 15,
        master_obs_id: "ep_0".into(),
        master_stars_count: stars.len(),
        total_detected_ref_stars: stars.len(),
        stamps_archived: false,
        transients_archived: false,
        ref_frame_digest: None,
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
        raw_bytes_ingested_total: 8000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };

    let mut store = roman_star_analyzer::timeseries::CandidateStampStore {
        schema_version: 1,
        stamp_size: 15,
        stars: std::collections::BTreeMap::new(),
    };
    let center_px = 7 * 15 + 7;
    for ei in 0..8usize {
        let dip = ei == 3 || ei == 6;
        let sc = if dip { 0.92f32 } else { 1.0f32 };
        let recs: Vec<RawStarEpoch> = (0..stars.len())
            .map(|id| {
                let s = if id == 0 { sc } else { 1.0 };
                RawStarEpoch {
                    flux_r15: 800.0 * s,
                    flux_r25: 1000.0 * s,
                    flux_r35: 1100.0 * s,
                    err_r15: 1.0,
                    err_r25: 1.0,
                    err_r35: 1.0,
                    sky_bg: 10.0,
                    sky_rms: 0.2,
                    dx_px: 0.0,
                    dy_px: 0.0,
                    dq_r15: 0,
                    dq_r25: 0,
                    dq_r35: 0,
                    flags: RawStarEpoch::FLAG_IN_BOUNDS
                        | RawStarEpoch::FLAG_CLEAN_R15
                        | RawStarEpoch::FLAG_CLEAN_R25
                        | RawStarEpoch::FLAG_CLEAN_R35,
                    flux_psf: 980.0 * s,
                    err_psf: 1.0,
                    flux_dia: 980.0 * s,
                    err_dia: 1.0,
                }
            })
            .collect();
        let obs_id = format!("ep_{ei}");
        let (ef, psha, asha) = arc.save_epoch_records(&obs_id, &recs).unwrap();
        manifest.epochs.push(ArchiveEpochEntry {
            obs_id: obs_id.clone(),
            source_uri: format!(
                "https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/{obs_id}.asdf"
            ),
            start_time: format!("2026-10-01T0{ei}:00:00Z"),

            mid_time: None,

            exp_time_s: None,
            hours_since_start: ei as f64,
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
            align_rms_px: 0.01,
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
        let mut raw_stamp = vec![50.0f32; 15 * 15]; // bright neighbor in corners!
        raw_stamp[center_px] = 200.0 * sc;
        let iso = roman_star_analyzer::timeseries::isolate_stamp_radial(&raw_stamp, 15);
        assert_eq!(iso[0], 0.0, "Outer corner neighbor must be stripped to 0");
        assert!((iso[center_px] - 200.0 * sc).abs() < 0.05);
        store.stars.entry(0).or_default().insert(obs_id, iso);
    }
    arc.save_manifest(&mut manifest).unwrap();
    fs::create_dir_all(arc.analysis_dir()).unwrap();
    fs::write(
        arc.analysis_dir().join("candidate_stamps.json"),
        serde_json::to_vec(&store).unwrap(),
    )
    .unwrap();

    let cfg = ReanalyzeConfig {
        aperture: ApertureChoice::R25,
        top_candidates: 5,
        min_chi2_red: 2.0,
        sys_floor_frac: 0.003,
        export_csv: false,
        write_outputs: true,
        force_include_star_id: None,
        detrend: false,
    };
    let (_sum, pkts) = reanalyze_archive(&arc, &cfg).unwrap();
    let p0 = pkts.iter().find(|p| p.star_id == 0).unwrap();
    assert_eq!(p0.epoch_stamps.len(), 8);
    assert_eq!(p0.epoch_stamps[0].len(), 225);
    assert_eq!(p0.epoch_stamps[0][0], 0.0);
    assert!(p0.stamp_diff[center_px] < -10.0);

    // Offline lookup must also pick up all 8 isolated frames from `candidate_stamps.json`!
    let lcfg = roman_star_analyzer::lookup::LookupConfig::default();
    let dossier =
        roman_star_analyzer::lookup::lookup_object(std::slice::from_ref(&dir), "#0", &lcfg)
            .unwrap();
    assert_eq!(dossier.epoch_stamps.len(), 8);
    assert_eq!(dossier.epoch_stamps[3].len(), 225);
    assert_eq!(dossier.epoch_stamps[3][0], 0.0);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn periodic_variables_never_starve_rubin_szapudi_microlensing_in_top_12() {
    use roman_star_analyzer::planet::paczynski_amp_fs;

    let dir = std::env::temp_dir().join(format!("roman_micro_queue_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let arc = RomanArchive::open_or_create(&dir).unwrap();

    // 12 bright sinusoidal variables (eta ~ 0.005) + 2 Rubin & Szapudi-scale FSPL lenses
    // (Star #12 = Rank 1 ~10% peak, Star #13 = Rank 2 ~6% peak) + 46 quiet reference stars!
    let n_stars = 60usize;
    let n_epochs = 240usize;
    let dt_hr = 20.0 / (n_epochs - 1) as f64;
    let catalog: Vec<ArchiveStar> = (0..n_stars)
        .map(|id| ArchiveStar {
            id,
            x_ref: 80.0 + (id % 10) as f64 * 30.0,
            y_ref: 80.0 + (id / 10) as f64 * 30.0,
            ra_deg: Some(80.5 + id as f64 * 0.001),
            dec_deg: Some(-69.3 - id as f64 * 0.001),
            ref_flux_r15: 800.0,
            ref_flux_r25: 1000.0,
            ref_flux_r35: 1050.0,
            ref_snr: 180.0,
            fwhm_px: 1.95,
            sharpness: 0.72,
            roundness: 0.01,
            psf_chi2: 1.0,
            is_extended: false,
        })
        .collect();
    let cat_digest = arc.save_catalog(&catalog).unwrap();
    let profile = ExtractionProfile::default();
    let mut manifest = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: env!("CARGO_PKG_VERSION").to_string(),
        profile_digest: profile.digest(),
        extraction_profile: profile,
        catalog_digest: cat_digest,
        snapshot_digest: String::new(),
        filter: Some("F146".into()),
        detector: Some("WFI04".into()),
        ra_v1: Some(80.5),
        dec_v1: Some(-69.3),
        pixel_scale_arcsec: 0.11,
        pixel_area_sr: 2.84e-13,
        stamp_size: 15,
        master_obs_id: "ep_000".into(),
        master_stars_count: n_stars,
        total_detected_ref_stars: n_stars,
        stamps_archived: false,
        transients_archived: false,
        ref_frame_digest: None,
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
        raw_bytes_ingested_total: 100_000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };

    let mut seed = 0x1234_5678_9ABC_DEF0u64;
    let mut next_g = || -> f32 {
        let mut u = || -> f64 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (((seed >> 11) as f64) / ((1u64 << 53) as f64)).clamp(1e-12, 1.0 - 1e-12)
        };
        ((-2.0 * u().ln()).sqrt() * (2.0 * std::f64::consts::PI * u()).cos()) as f32
    };

    for ei in 0..n_epochs {
        let hrs = ei as f64 * dt_hr;
        let obs_id = format!("ep_{ei:03}");
        let recs: Vec<RawStarEpoch> = (0..n_stars)
            .map(|id| {
                let noise = 0.004 * next_g();
                let mult = if id < 12 {
                    // 12 smooth sinusoidal periodic variables with tiny Von Neumann eta!
                    let period = 4.0 + id as f64 * 0.7;
                    1.0 + 0.08 * (2.0 * std::f64::consts::PI * hrs / period).sin() as f32 + noise
                } else if id == 12 {
                    // Rubin & Szapudi Rank #1 scale (~10% FSPL brightening)
                    paczynski_amp_fs(hrs, 8.5, 0.55, 2.5, 4.3) as f32 + noise
                } else if id == 13 {
                    // Rubin & Szapudi Rank #2 scale (~6% FSPL brightening)
                    paczynski_amp_fs(hrs, 13.0, 0.50, 4.8, 5.6) as f32 + noise
                } else {
                    1.0 + noise
                };
                RawStarEpoch {
                    flux_r15: 800.0 * mult,
                    flux_r25: 1000.0 * mult,
                    flux_r35: 1050.0 * mult,
                    err_r15: 3.5,
                    err_r25: 4.0,
                    err_r35: 4.5,
                    sky_bg: 5.0,
                    sky_rms: 0.1,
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
                    flux_psf: 980.0 * mult,
                    err_psf: 3.8,
                    flux_dia: 980.0 * mult,
                    err_dia: 3.8,
                }
            })
            .collect();
        let (ef, psha, asha) = arc.save_epoch_records(&obs_id, &recs).unwrap();
        manifest.epochs.push(ArchiveEpochEntry {
            obs_id,
            source_uri: format!("local://ep_{ei:03}.asdf"),
            start_time: format!("2026-11-29T{:02}:{:02}:00Z", (ei / 12) % 24, (ei * 5) % 60),

            mid_time: None,

            exp_time_s: None,
            hours_since_start: hrs,
            filter: Some("F146".into()),
            detector: Some("WFI04".into()),
            conversion_megajanskys: Some(0.215),
            raw_bytes: 1000,
            input_sha256: format!("{:064x}", ei + 100),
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
            affine: Default::default(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.01,
            matched_align_stars: n_stars,
            alignment_accepted: true,
            global_sky_bg: 5.0,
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

    // Default top_candidates = 12 MUST recover BOTH Rank #1 (#12) and Rank #2 (#13)
    // as `microlensing_candidate` despite 12 competing sinusoidal variables!
    let cfg = ReanalyzeConfig {
        aperture: ApertureChoice::R25,
        top_candidates: 12,
        min_chi2_red: 4.0,
        sys_floor_frac: 0.003,
        export_csv: false,
        write_outputs: true,
        force_include_star_id: None,
        detrend: false,
    };
    let (_sum, pkts) = reanalyze_archive(&arc, &cfg).unwrap();
    assert_eq!(pkts.len(), 12);
    let p12 = pkts
        .iter()
        .find(|p| p.star_id == 12)
        .expect("Rank #1 FSPL microlensing (#12) must appear in default top-12 packets");
    let p13 = pkts
        .iter()
        .find(|p| p.star_id == 13)
        .expect("Rank #2 FSPL microlensing (#13) must appear in default top-12 packets");
    assert_eq!(p12.classification, "microlensing_candidate");
    assert_eq!(p13.classification, "microlensing_candidate");
    assert_eq!(p12.vetting_status, "PASS");
    assert_eq!(p13.vetting_status, "PASS");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reanalyze_export_csv_and_dia_fail_closed_without_dia_records() {
    let dir = std::env::temp_dir().join(format!("roman_csv_dia_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let arc = RomanArchive::open_or_create(&dir).unwrap();

    // 80 stars > needed_vec size, and NO FLAG_HAS_DIA on epochs -> tests BOTH P1.3 and P1.4!
    let n_stars = 80usize;
    let n_epochs = 8usize;
    let catalog: Vec<ArchiveStar> = (0..n_stars)
        .map(|id| ArchiveStar {
            id,
            x_ref: 50.0 + id as f64 * 10.0,
            y_ref: 50.0 + (id % 8) as f64 * 15.0,
            ra_deg: Some(268.5),
            dec_deg: Some(-28.6),
            ref_flux_r15: 80.0,
            ref_flux_r25: 100.0 + id as f32,
            ref_flux_r35: 110.0,
            ref_snr: 120.0,
            fwhm_px: 2.0,
            sharpness: 0.7,
            roundness: 0.0,
            psf_chi2: 1.0,
            is_extended: false,
        })
        .collect();
    let cat_digest = arc.save_catalog(&catalog).unwrap();
    let profile = ExtractionProfile::default();
    let mut manifest = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: env!("CARGO_PKG_VERSION").to_string(),
        profile_digest: profile.digest(),
        extraction_profile: profile,
        catalog_digest: cat_digest,
        snapshot_digest: String::new(),
        filter: Some("F146".into()),
        detector: Some("WFI01".into()),
        ra_v1: Some(268.5),
        dec_v1: Some(-28.6),
        pixel_scale_arcsec: 0.11,
        pixel_area_sr: 2.84e-13,
        stamp_size: 15,
        master_obs_id: "ep_000".into(),
        master_stars_count: n_stars,
        total_detected_ref_stars: n_stars,
        stamps_archived: false,
        transients_archived: false,
        ref_frame_digest: None,
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
        raw_bytes_ingested_total: 8000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };
    for ei in 0..n_epochs {
        let obs_id = format!("ep_{ei:03}");
        let recs: Vec<RawStarEpoch> = (0..n_stars)
            .map(|id| RawStarEpoch {
                flux_r15: 80.0,
                flux_r25: 100.0 + id as f32,
                flux_r35: 110.0,
                err_r15: 0.5,
                err_r25: 0.5,
                err_r35: 0.6,
                sky_bg: 1.0,
                sky_rms: 0.1,
                dx_px: 0.0,
                dy_px: 0.0,
                dq_r15: 0,
                dq_r25: 0,
                dq_r35: 0,
                // Note: NO FLAG_HAS_DIA set!
                flags: RawStarEpoch::FLAG_IN_BOUNDS
                    | RawStarEpoch::FLAG_CLEAN_R15
                    | RawStarEpoch::FLAG_CLEAN_R25
                    | RawStarEpoch::FLAG_CLEAN_R35
                    | RawStarEpoch::FLAG_HAS_PSF_DIA,
                flux_psf: 95.0 + id as f32,
                err_psf: 0.5,
                flux_dia: 0.0,
                err_dia: 0.0,
            })
            .collect();
        let (ef, psha, asha) = arc.save_epoch_records(&obs_id, &recs).unwrap();
        manifest.epochs.push(ArchiveEpochEntry {
            obs_id,
            source_uri: format!("local://ep_{ei:03}.asdf"),
            start_time: format!("2026-10-01T{:02}:00:00Z", ei),

            mid_time: None,

            exp_time_s: None,
            hours_since_start: ei as f64,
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
            affine: Default::default(),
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

    // P1.3: export_csv MUST succeed without index-out-of-bounds panic and write all 80*8 rows!
    let cfg_csv = ReanalyzeConfig {
        aperture: ApertureChoice::R25,
        export_csv: true,
        ..Default::default()
    };
    let (sum, _) = reanalyze_archive(&arc, &cfg_csv).unwrap();
    assert_eq!(sum.dia_epochs_available, 0);
    let csv = fs::read_to_string(arc.analysis_dir().join("lightcurves.csv")).unwrap();
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(lines.len(), 1 + n_stars * n_epochs);
    assert!(lines.last().unwrap().starts_with("79,"));

    // P1.4: requesting `--aperture dia` when dia_epochs_available < 2 MUST fail closed!
    let cfg_dia = ReanalyzeConfig {
        aperture: ApertureChoice::Dia,
        ..Default::default()
    };
    assert!(
        reanalyze_archive(&arc, &cfg_dia).is_err(),
        "--aperture dia must fail closed when archive lacks genuine DIA records"
    );

    // P1.6: ExtractionProfile::for_options binds `use_dumo` cleanly
    let p_dumo = ExtractionProfile::for_options(0, true);
    let p_nodumo = ExtractionProfile::for_options(0, false);
    assert_ne!(p_dumo.digest(), p_nodumo.digest());
    assert!(ExtractionProfile::is_accepted_canonical_digest(
        &p_dumo.digest()
    ));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn phase2_epsf_crowded_scene_and_detrend_preserve_transit_depth() {
    use roman_star_analyzer::detrend::{detrend_subpixel_and_centroid, SysRemBasis};
    use roman_star_analyzer::epsf::{fit_crowded_scene_flux, EmpiricalPsfGrid, StarSpatialIndex};

    // 1. Build synthetic 128x128 frame with 20 isolated stars (to train empirical ePSF)
    //    plus a crowded pair separated by 2.5 px (target flux=200, bright neighbor flux=800)!
    let w = 128usize;
    let h = 128usize;
    let mut img = vec![2.0f32; w * h];
    let valid = vec![1u8; w * h];
    let sigma = 0.85f64;
    let add_star = |buf: &mut [f32], cx: f64, cy: f64, flux: f64| {
        let norm = flux / (2.0 * std::f64::consts::PI * sigma * sigma);
        for y in ((cy - 5.0).max(0.0) as usize)..=((cy + 5.0).min((h - 1) as f64) as usize) {
            for x in ((cx - 5.0).max(0.0) as usize)..=((cx + 5.0).min((w - 1) as f64) as usize) {
                let r2 = (x as f64 - cx).powi(2) + (y as f64 - cy).powi(2);
                buf[y * w + x] += (norm * (-r2 / (2.0 * sigma * sigma)).exp()) as f32;
            }
        }
    };
    let mut catalog = Vec::new();
    let mut positions = Vec::new();
    for iy in 0..4 {
        for ix in 0..4 {
            let cx = 18.0 + ix as f64 * 28.0;
            let cy = 18.0 + iy as f64 * 28.0;
            add_star(&mut img, cx, cy, 500.0);
            catalog.push(ArchiveStar {
                id: catalog.len(),
                x_ref: cx,
                y_ref: cy,
                ra_deg: None,
                dec_deg: None,
                ref_flux_r15: 450.0,
                ref_flux_r25: 500.0,
                ref_flux_r35: 500.0,
                ref_snr: 120.0,
                fwhm_px: 2.0,
                sharpness: 0.75,
                roundness: 0.0,
                psf_chi2: 1.0,
                is_extended: false,
            });
            positions.push((cx, cy));
        }
    }
    // Crowded target (idx 16) at (60.0, 60.0) with flux 200 and bright neighbor (idx 17) at (62.5, 60.0) with flux 800
    add_star(&mut img, 60.0, 60.0, 200.0);
    add_star(&mut img, 62.5, 60.0, 800.0);
    for &(cx, cy, f) in &[(60.0, 60.0, 200.0f32), (62.5, 60.0, 800.0f32)] {
        catalog.push(ArchiveStar {
            id: catalog.len(),
            x_ref: cx,
            y_ref: cy,
            ra_deg: None,
            dec_deg: None,
            ref_flux_r15: f * 0.9,
            ref_flux_r25: f,
            ref_flux_r35: f,
            ref_snr: 80.0,
            fwhm_px: 2.0,
            sharpness: 0.75,
            roundness: 0.0,
            psf_chi2: 1.0,
            is_extended: false,
        });
        positions.push((cx, cy));
    }

    let grid = EmpiricalPsfGrid::build(&img, &valid, w, h, &catalog, &positions, 2);
    assert!(grid.total_stars_used >= 10);
    let idx = StarSpatialIndex::build(w, h, &positions);
    let nbrs = idx.neighbors_within(16, 60.0, 60.0, &positions, 4.5, 4);
    assert_eq!(nbrs.len(), 1);
    let (f_scene, _err) = fit_crowded_scene_flux(
        &img, &valid, None, None, w, h, 60.0, 60.0, 2.0, 0.05, &grid, &nbrs,
    )
    .expect("crowded scene ePSF fit must succeed");
    // Simultaneous target + neighbor fit recovers target flux (~200), NOT blended ~450!
    assert!(
        (f_scene - 200.0).abs() < 30.0,
        "Simultaneous crowded ePSF should separate 200-flux target from 800-flux neighbor, got {f_scene:.1}"
    );

    // 2. SysRem + sub-pixel detrending reduces common-mode systematics while preserving 0.5% transit depth within <5%!
    let n_ep = 60usize;
    let common_mode: Vec<f32> = (0..n_ep).map(|i| 0.008 * (i as f32 * 0.25).sin()).collect();
    let dx: Vec<f32> = (0..n_ep).map(|i| 0.15 * (i as f32 * 0.4).cos()).collect();
    let dy: Vec<f32> = (0..n_ep).map(|i| -0.10 * (i as f32 * 0.3).sin()).collect();
    let clean = vec![true; n_ep];
    let errs = vec![0.001f32; n_ep];
    let mut ref_rels = Vec::new();
    let mut ref_errs = Vec::new();
    let mut ref_cleans = Vec::new();
    for r in 0..15 {
        let coeff = 0.6 + r as f32 * 0.08;
        ref_rels.push(
            (0..n_ep)
                .map(|i| 1.0 + coeff * common_mode[i])
                .collect::<Vec<f32>>(),
        );
        ref_errs.push(errs.clone());
        ref_cleans.push(clean.clone());
    }
    let basis = SysRemBasis::fit(&ref_rels, &ref_errs, &ref_cleans, 2);
    // Target has common_mode + sub-pixel slope + genuine 0.5% (5000 ppm) transit at epochs 25..31!
    let target: Vec<f32> = (0..n_ep)
        .map(|i| {
            let dip = if (25..31).contains(&i) { 0.005 } else { 0.0 };
            1.0 + 1.0 * common_mode[i] + 0.01 * dx[i] - dip
        })
        .collect();
    let after_sr = basis.apply(&target, &errs, &clean);
    let detrended = detrend_subpixel_and_centroid(&after_sr, &errs, &dx, &dy, &clean);
    let out_vals: Vec<f32> = (0..n_ep)
        .filter(|i| !(25..31).contains(i))
        .map(|i| detrended[i])
        .collect();
    let out_mean = out_vals.iter().sum::<f32>() / out_vals.len() as f32;
    let in_mean = (25..31).map(|i| detrended[i]).sum::<f32>() / 6.0;
    let meas_depth = (out_mean - in_mean) / out_mean;
    let rel_bias = ((meas_depth - 0.005) / 0.005).abs();
    assert!(
        rel_bias < 0.05,
        "Detrending must preserve transit depth within <5%, got measured={meas_depth:.5} (bias={:.1}%)",
        rel_bias * 100.0
    );
}

#[test]
fn reanalyze_detrend_pass3_removes_spatial_zp_tilt_with_low_depth_bias() {
    let dir = std::env::temp_dir().join(format!("roman_detrend_zp_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let arc = RomanArchive::open_or_create(&dir).unwrap();

    // 64 stars spread cleanly across the 4088x4088 detector; Star #0 sits in the corner (120, 120)
    // and has a 1.00% transit while every non-master epoch carries a +/-2.5% spatial zeropoint tilt!
    let n_stars = 64usize;
    let n_epochs = 48usize;
    let catalog: Vec<ArchiveStar> = (0..n_stars)
        .map(|id| {
            let ix = id % 8;
            let iy = id / 8;
            ArchiveStar {
                id,
                x_ref: 120.0 + ix as f64 * 540.0,
                y_ref: 120.0 + iy as f64 * 540.0,
                ra_deg: Some(268.5 + ix as f64 * 0.01),
                dec_deg: Some(-28.6 - iy as f64 * 0.01),
                ref_flux_r15: 900.0,
                ref_flux_r25: 1000.0,
                ref_flux_r35: 1050.0,
                ref_snr: 300.0,
                fwhm_px: 1.95,
                sharpness: 0.72,
                roundness: 0.01,
                psf_chi2: 1.0,
                is_extended: false,
            }
        })
        .collect();
    let cat_digest = arc.save_catalog(&catalog).unwrap();
    let profile = ExtractionProfile::default();
    let mut manifest = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: env!("CARGO_PKG_VERSION").to_string(),
        profile_digest: profile.digest(),
        extraction_profile: profile,
        catalog_digest: cat_digest,
        snapshot_digest: String::new(),
        filter: Some("F146".into()),
        detector: Some("WFI01".into()),
        ra_v1: Some(268.5),
        dec_v1: Some(-28.6),
        pixel_scale_arcsec: 0.11,
        pixel_area_sr: 2.84e-13,
        stamp_size: 15,
        master_obs_id: "ep_000".into(),
        master_stars_count: n_stars,
        total_detected_ref_stars: n_stars,
        stamps_archived: false,
        transients_archived: false,
        ref_frame_digest: None,
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
        raw_bytes_ingested_total: 48_000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };

    for ei in 0..n_epochs {
        let obs_id = format!("ep_{ei:03}");
        let tilt = if ei == 0 {
            0.0f64
        } else {
            0.025 * ((ei as f64 * 0.35).sin())
        };
        let recs: Vec<RawStarEpoch> = catalog
            .iter()
            .map(|st| {
                let u = (st.x_ref - 2044.0) / 2044.0;
                let v = (st.y_ref - 2044.0) / 2044.0;
                let spatial_gain = (1.0 + tilt * u - 0.6 * tilt * v) as f32;
                let transit_mult = if st.id == 0 && (20..26).contains(&ei) {
                    0.99f32
                } else {
                    1.0f32
                };
                let m = transit_mult / spatial_gain;
                RawStarEpoch {
                    flux_r15: 900.0 * m,
                    flux_r25: 1000.0 * m,
                    flux_r35: 1050.0 * m,
                    err_r15: 0.9,
                    err_r25: 1.0,
                    err_r35: 1.1,
                    sky_bg: 5.0,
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
                    flux_psf: 980.0 * m,
                    err_psf: 0.95,
                    flux_dia: 980.0 * m,
                    err_dia: 0.95,
                }
            })
            .collect();
        let (ef, psha, asha) = arc.save_epoch_records(&obs_id, &recs).unwrap();
        manifest.epochs.push(ArchiveEpochEntry {
            obs_id,
            source_uri: format!("local://ep_{ei:03}.asdf"),
            start_time: format!("2026-10-01T{:02}:{:02}:00Z", (ei / 2) % 24, (ei % 2) * 30),

            mid_time: None,

            exp_time_s: None,
            hours_since_start: ei as f64 * 0.5,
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
            affine: Default::default(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.01,
            matched_align_stars: n_stars,
            alignment_accepted: true,
            global_sky_bg: 5.0,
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

    let cfg = ReanalyzeConfig {
        aperture: ApertureChoice::R25,
        top_candidates: 12,
        min_chi2_red: 3.0,
        sys_floor_frac: 0.001,
        export_csv: false,
        write_outputs: false,
        force_include_star_id: Some(0),
        detrend: true,
    };
    let (_sum, pkts) = reanalyze_archive(&arc, &cfg).unwrap();
    let p0 = pkts
        .iter()
        .find(|p| p.star_id == 0)
        .expect("Corner transit star #0 must be recovered with --detrend");
    let oot: Vec<f64> = p0
        .light_curve
        .iter()
        .enumerate()
        .filter(|(ei, _)| !(20..26).contains(ei))
        .map(|(_, pt)| pt.rel_flux as f64)
        .collect();
    let oot_mean = oot.iter().sum::<f64>() / oot.len() as f64;
    let oot_rms =
        (oot.iter().map(|v| (v - oot_mean).powi(2)).sum::<f64>() / oot.len() as f64).sqrt();
    assert!(
        oot_rms < 0.001,
        "Pass 3 spatial ZP detrending must remove 2.5% spatial tilt to <0.1% OOT RMS, got {:.4}%",
        oot_rms * 100.0
    );
    let tr = p0
        .planet_analysis
        .transit
        .as_ref()
        .expect("Transit must be fitted on corner star #0");
    let rel_bias = ((tr.depth - 0.01) / 0.01).abs();
    assert!(
        rel_bias < 0.05,
        "Corner transit depth bias must stay <5% under 2.5% spatial ZP tilt, got depth={:.5} (bias={:.1}%)",
        tr.depth,
        rel_bias * 100.0
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn blind_reanalyze_ranks_faint_isolated_fspl_first_ahead_of_40_bright_smooth_variables() {
    use roman_star_analyzer::planet::paczynski_amp_fs;

    let dir = std::env::temp_dir().join(format!("roman_blind_ml_rank_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let arc = RomanArchive::open_or_create(&dir).unwrap();

    // 40 bright smooth/periodic/drifting variables (IDs 0..40) + 1 faint isolated Rank #1 FSPL
    // event (ID 40, t_E = 0.11h < 0.163h cadence, rho = 4.8, FWHM ~ 1.0h) + 159 quiet stars!
    let n_stars = 200usize;
    let n_epochs = 131usize;
    let span = 21.2f64;

    let catalog: Vec<ArchiveStar> = (0..n_stars)
        .map(|id| {
            let base_flux = if id < 40 {
                2000.0 // bright smooth/periodic variables
            } else if id == 40 {
                160.0 // faint Rank #1 FSPL target
            } else {
                2000.0 // bright quiet field stars for clean zeropoint anchoring
            };
            ArchiveStar {
                id,
                x_ref: 60.0 + (id % 10) as f64 * 80.0,
                y_ref: 60.0 + (id / 10) as f64 * 80.0,
                ra_deg: Some(80.80 + (id % 10) as f64 * 0.002),
                dec_deg: Some(-69.40 + (id / 10) as f64 * 0.002),
                ref_flux_r15: base_flux * 0.85,
                ref_flux_r25: base_flux,
                ref_flux_r35: base_flux * 1.05,
                ref_snr: if id == 40 { 70.0 } else { 220.0 },
                fwhm_px: 2.0,
                sharpness: 0.72,
                roundness: 0.02,
                psf_chi2: 1.0,
                is_extended: false,
            }
        })
        .collect();
    let cat_digest = arc.save_catalog(&catalog).unwrap();
    let profile = ExtractionProfile::default();
    let mut manifest = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: env!("CARGO_PKG_VERSION").to_string(),
        profile_digest: profile.digest(),
        extraction_profile: profile,
        catalog_digest: cat_digest,
        snapshot_digest: String::new(),
        filter: Some("F146".into()),
        detector: Some("WFI04".into()),
        ra_v1: Some(80.80),
        dec_v1: Some(-69.40),
        pixel_scale_arcsec: 0.11,
        pixel_area_sr: 2.84e-13,
        stamp_size: 15,
        master_obs_id: "ep_000".into(),
        master_stars_count: n_stars,
        total_detected_ref_stars: n_stars,
        stamps_archived: false,
        transients_archived: false,
        ref_frame_digest: None,
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
        raw_bytes_ingested_total: 10000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };

    for ei in 0..n_epochs {
        let obs_id = format!("ep_{ei:03}");
        let hr = ei as f64 * (span / (n_epochs - 1) as f64);
        let recs: Vec<RawStarEpoch> = (0..n_stars)
            .map(|id| {
                let base = catalog[id].ref_flux_r25 as f64;
                let rel = if id < 20 {
                    // Bright smooth sinusoids (periods 8..28h)
                    let per = 8.0 + (id as f64) * 1.0;
                    1.0 + 0.08 * (2.0 * std::f64::consts::PI * hr / per + id as f64).sin()
                } else if id < 30 {
                    // Bright visit-wide broad quadratic humps
                    let u = (hr - 0.5 * span) / (0.5 * span);
                    1.0 + 0.06 * (1.0 - u * u)
                } else if id < 40 {
                    // Bright monotonic slow rises/declines
                    let sgn = if id % 2 == 0 { 1.0 } else { -1.0 };
                    1.0 + sgn * 0.05 * (hr / span)
                } else if id == 40 {
                    // Faint isolated sub-cadence t_E FSPL microlensing event!
                    paczynski_amp_fs(hr, 11.74, 0.11, 3.4, 4.8)
                } else {
                    1.0
                };
                let f25 = (base * rel) as f32;
                let e25 = (base * if id == 40 { 0.011 } else { 0.005 }) as f32;
                RawStarEpoch {
                    flux_r15: f25 * 0.85,
                    flux_r25: f25,
                    flux_r35: f25 * 1.05,
                    err_r15: e25,
                    err_r25: e25,
                    err_r35: e25,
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
                        | RawStarEpoch::FLAG_CLEAN_R35,
                    flux_psf: 0.0,
                    err_psf: 0.0,
                    flux_dia: 0.0,
                    err_dia: 0.0,
                }
            })
            .collect();
        let (ef, psha, asha) = arc.save_epoch_records(&obs_id, &recs).unwrap();
        manifest.epochs.push(ArchiveEpochEntry {
            obs_id,
            source_uri: format!("local://ep_{ei:03}.asdf"),
            start_time: roman_star_analyzer::cutout::format_iso_utc_from_seconds(
                1_796_000_000.0 + hr * 3600.0,
            ),
            mid_time: None,
            exp_time_s: Some(70.0),
            hours_since_start: hr,
            filter: Some("F146".into()),
            detector: Some("WFI04".into()),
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
            affine: Default::default(),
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

    // Completely BLIND reanalyze (force_include_star_id: None, default top_candidates: 25)
    let cfg = ReanalyzeConfig {
        aperture: ApertureChoice::R25,
        top_candidates: 25,
        write_outputs: false,
        ..Default::default()
    };
    let (_sum, pkts) = reanalyze_archive(&arc, &cfg).unwrap();
    assert!(!pkts.is_empty());
    let summary_top: Vec<String> = pkts
        .iter()
        .take(5)
        .map(|p| {
            format!(
                "id={} cls={} grp={:?} vet={} ml={} fl={}",
                p.star_id,
                p.classification,
                p.discovery_group,
                p.vetting_status,
                p.planet_analysis.microlensing.is_some(),
                p.planet_analysis.flare.is_some()
            )
        })
        .collect();
    assert_eq!(
        pkts[0].star_id, 40,
        "Faint isolated FSPL event (#40) must rank #1 blind ahead of 40 bright smooth/periodic/drifting variables, got top5={summary_top:?}"
    );
    assert_eq!(pkts[0].classification, "microlensing_candidate");
    assert_eq!(pkts[0].vetting_status, "PASS");
    let ml_fps: Vec<usize> = pkts
        .iter()
        .filter(|p| p.classification == "microlensing_candidate" && p.star_id < 40)
        .map(|p| p.star_id)
        .collect();
    assert!(
        ml_fps.is_empty(),
        "Zero smooth/periodic/drifting variables may be classified as microlensing_candidate, got {ml_fps:?}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn epoch_systematic_resets_confidence_and_dq_invalid_r35_or_comp_never_falsely_vetoes() {
    let dir = std::env::temp_dir().join(format!(
        "roman_astra_p1_dq_and_sys_conf_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let arc = RomanArchive::open_or_create(&dir).unwrap();
    let n_stars = 60usize;
    let n_epochs = 20usize;

    let stars: Vec<ArchiveStar> = (0..n_stars)
        .map(|i| ArchiveStar {
            id: i,
            x_ref: 400.0 + (i % 10) as f64 * 120.0,
            y_ref: 400.0 + (i / 10) as f64 * 120.0,
            ra_deg: Some(268.0 + (i as f64) * 0.001),
            dec_deg: Some(-29.0 + (i as f64) * 0.001),
            ref_flux_r15: 1000.0,
            ref_flux_r25: 1000.0,
            ref_flux_r35: 1000.0,
            ref_snr: 100.0,
            fwhm_px: 1.9,
            sharpness: 0.5,
            roundness: 0.02,
            psf_chi2: 1.0,
            is_extended: false,
        })
        .collect();
    let cat_digest = arc.save_catalog(&stars).unwrap();
    let prof = ExtractionProfile::default();
    let mut manifest = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: "roman-l2-v4-mjy-rce3".into(),
        profile_digest: prof.digest(),
        extraction_profile: prof,
        catalog_digest: cat_digest,
        snapshot_digest: String::new(),
        filter: Some("F146".into()),
        detector: Some("WFI01".into()),
        ra_v1: Some(268.0),
        dec_v1: Some(-29.0),
        pixel_area_sr: 2.84e-13,
        pixel_scale_arcsec: 0.11,
        stamp_size: 15,
        master_obs_id: "ep_000".into(),
        master_stars_count: n_stars,
        total_detected_ref_stars: n_stars,
        stamps_archived: false,
        transients_archived: false,
        ref_frame_digest: None,
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
        raw_bytes_ingested_total: 20_000,
        archive_bytes_total: 0,
        compression_ratio: 10.0,
        epochs: Vec::new(),
    };

    for ei in 0..n_epochs {
        let obs_id = format!("ep_{ei:03}");
        let mut recs = Vec::with_capacity(n_stars);
        for si in 0..n_stars {
            let jitter = if si == 0 {
                0.0f32
            } else {
                (((ei * 7 + si * 13) % 5) as f32 - 2.0) * 1.0
            };
            let mut f15 = 1000.0f32 + jitter;
            let mut f25 = 1000.0f32 + jitter;
            let mut f35 = 1000.0f32 + jitter;
            let mut fpsf = 1000.0f32 + jitter;
            let mut dq25 = 0u32;
            let mut dq35 = 0u32;
            if si == 0 && (6..=8).contains(&ei) {
                // 3.1% genuine r25/psf dip, r15=1.48% (47.7% of r25 -> passes core check, but
                // would falsely trigger outward_blend if DQ-invalid r35=800.0 were NOT skipped!)
                f15 = 985.2;
                f25 = 969.0;
                fpsf = 969.0;
                f35 = 800.0;
                dq35 = 1;
            }
            if si == 1 && (6..=8).contains(&ei) {
                f15 = 850.0;
                f25 = 850.0;
                f35 = 850.0;
                fpsf = 850.0;
                dq25 = 1;
            }
            if (5..17).contains(&si) && (12..=14).contains(&ei) {
                f15 = 965.0;
                f25 = 965.0;
                f35 = 965.0;
                fpsf = 965.0;
            }
            let mut fl = clean_flags() | RawStarEpoch::FLAG_HAS_PSF_DIA;
            if dq25 != 0 {
                fl &= !RawStarEpoch::FLAG_CLEAN_R25;
            }
            if dq35 != 0 {
                fl &= !RawStarEpoch::FLAG_CLEAN_R35;
            }
            recs.push(RawStarEpoch {
                flux_r15: f15,
                err_r15: 2.0,
                flux_r25: f25,
                err_r25: 2.0,
                flux_r35: f35,
                err_r35: 2.0,
                flux_psf: fpsf,
                err_psf: 2.0,
                flux_dia: 0.0,
                err_dia: 2.0,
                sky_bg: 10.0,
                sky_rms: 1.0,
                dx_px: 0.0,
                dy_px: 0.0,
                dq_r15: 0,
                dq_r25: dq25,
                dq_r35: dq35,
                flags: fl,
            });
        }
        let (ef, psha, asha) = arc.save_epoch_records(&obs_id, &recs).unwrap();
        manifest.epochs.push(ArchiveEpochEntry {
            obs_id,
            source_uri: format!(
                "https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/test_{ei:03}.asdf"
            ),
            start_time: format!("2026-09-29T{:02}:00:00Z", ei),
            mid_time: None,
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
            transient_file: None,
            transient_sha256: None,
            transient_count: None,
            affine: Default::default(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.01,
            matched_align_stars: n_stars,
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
    arc.save_manifest(&mut manifest).unwrap();

    let cfg = ReanalyzeConfig {
        aperture: ApertureChoice::R25,
        top_candidates: 25,
        min_chi2_red: 2.0,
        sys_floor_frac: 0.003,
        write_outputs: false,
        ..Default::default()
    };
    let (_sum, pkts) = reanalyze_archive(&arc, &cfg).unwrap();
    let p0 = pkts.iter().find(|p| p.star_id == 0).unwrap_or_else(|| {
        panic!(
            "Genuine transit star #0 must be present; got ids={:?}",
            pkts.iter()
                .map(|p| (p.star_id, &p.classification, &p.vetting_status))
                .collect::<Vec<_>>()
        )
    });
    assert_eq!(p0.classification, "transit_candidate");
    assert!(
        p0.comparison_stars.iter().any(|c| c.star_id == 1),
        "Corrupted DQ-invalid comparison star #1 must actually be selected in comparison_stars, got {:?}",
        p0.comparison_stars.iter().map(|c| c.star_id).collect::<Vec<_>>()
    );
    assert_eq!(
        p0.vetting_status, "PASS",
        "DQ-invalid r35 & comparison-star measurements must NEVER falsely veto genuine transit"
    );
    assert_eq!(p0.confidence.as_deref(), Some("HIGH"));

    let p5 = pkts
        .iter()
        .find(|p| p.star_id == 5)
        .expect("Systematic-dip star #5 must be present");
    assert_eq!(p5.vetting_status, "EPOCH_SYSTEMATIC");
    assert_eq!(
        p5.confidence.as_deref(),
        Some("VETOED"),
        "EPOCH_SYSTEMATIC hard veto MUST assign VETOED disposition so it never leaks into HIGH/MEDIUM/LOW"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn early_sysrem_drops_empirical_floor_and_recovers_shallow_lens_plus_m13_settling_veto() {
    use roman_star_analyzer::planet::paczynski_amp_fs;

    // Part A: 60 stars x 80 epochs with a 3% correlated chip-wide breathing mode (lifting raw
    // empirical noise floor to ~3%, mimicking un-detrended LMC WFI04) + a shallow +4% FSPL lens
    // on star #59. With `--detrend`, early-pass SysRem crushes the empirical floor and recovers #59!
    let dir_a = std::env::temp_dir().join(format!("roman_early_sysrem_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir_a);
    let arc_a = RomanArchive::open_or_create(&dir_a).unwrap();
    let n_stars = 60usize;
    let n_epochs = 80usize;
    let span = 12.0f64;

    let catalog: Vec<ArchiveStar> = (0..n_stars)
        .map(|id| ArchiveStar {
            id,
            x_ref: 200.0 + (id % 10) as f64 * 350.0,
            y_ref: 200.0 + (id / 10) as f64 * 550.0,
            ra_deg: Some(80.5 + (id % 10) as f64 * 0.01),
            dec_deg: Some(-69.3 + (id / 10) as f64 * 0.01),
            ref_flux_r15: 750.0,
            ref_flux_r25: 1000.0,
            ref_flux_r35: 1050.0,
            ref_snr: 180.0,
            fwhm_px: 2.0,
            sharpness: 0.72,
            roundness: 0.02,
            psf_chi2: 1.0,
            is_extended: false,
        })
        .collect();
    let cat_dig = arc_a.save_catalog(&catalog).unwrap();
    let prof = ExtractionProfile::default();
    let mut manifest = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: "0.3.0".into(),
        profile_digest: prof.digest(),
        extraction_profile: prof,
        detector: Some("WFI04".into()),
        filter: Some("F146".into()),
        master_obs_id: "sysrem_ep0".into(),
        pixel_scale_arcsec: 0.11,
        pixel_area_sr: 2.84e-13,
        ra_v1: Some(80.5),
        dec_v1: Some(-69.3),
        catalog_digest: cat_dig,
        master_stars_count: n_stars,
        total_detected_ref_stars: n_stars,
        stamps_archived: false,
        stamp_size: 0,
        transients_archived: false,
        ref_frame_digest: None,
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
        snapshot_digest: String::new(),
        raw_bytes_ingested_total: 0,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };

    for ei in 0..n_epochs {
        let t = ei as f64 * (span / (n_epochs - 1) as f64);
        // Non-spatial common-mode thermal/jitter wave (+/- 3.8%, zero mean) that scalar ZP/plane
        // cannot remove because each star has its own coupling coefficient `0.5..1.5`!
        let mode1 = 0.038 * (std::f64::consts::TAU * t / 3.1).sin();
        let mode2 = 0.022 * (std::f64::consts::TAU * t / 1.37 + 0.7).cos();
        let mut recs = Vec::with_capacity(n_stars);
        for id in 0..n_stars {
            // Alternate sign of coupling so the chip-wide median stays ~1.0 (uncorrected by scalar ZP!)
            let sign = if id % 2 == 0 { 1.0 } else { -1.0 };
            let c1 = sign * (0.7 + 0.5 * ((id % 5) as f64 / 4.0));
            let c2 = if id % 3 == 0 { 0.8 } else { -0.6 };
            let mut rel = 1.0 + c1 * mode1 + c2 * mode2;
            if id == 59 {
                // Shallow +4.2% FSPL microlensing bump at t0 = 6.2h (Rubin & Szapudi regime)
                let amp = paczynski_amp_fs(t, 6.2, 0.25, 2.2, 4.0);
                rel *= amp;
            }
            let f = (1000.0 * rel) as f32;
            recs.push(RawStarEpoch {
                flux_r15: f * 0.75,
                err_r15: 3.0,
                flux_r25: f,
                err_r25: 3.5,
                flux_r35: f * 1.05,
                err_r35: 4.5,
                flux_psf: f,
                err_psf: 3.5,
                flux_dia: (f - 1000.0),
                err_dia: 3.5,
                sky_bg: 10.0,
                sky_rms: 0.5,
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
            });
        }
        let obs_id = format!("sysrem_ep{ei:03}");
        let (ef, psha, asha) = arc_a.save_epoch_records(&obs_id, &recs).unwrap();
        manifest.epochs.push(ArchiveEpochEntry {
            obs_id,
            source_uri: format!("s3://test/{ei}"),
            start_time: format!("2026-11-29T{:02}:{:02}:00Z", ei / 6, (ei % 6) * 10),
            mid_time: None,
            exp_time_s: Some(60.0),
            hours_since_start: t,
            filter: Some("F146".into()),
            detector: Some("WFI04".into()),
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
            affine: Default::default(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.01,
            matched_align_stars: n_stars,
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
    arc_a.save_manifest(&mut manifest).unwrap();

    let cfg_raw = ReanalyzeConfig {
        aperture: ApertureChoice::R25,
        top_candidates: 0,
        min_chi2_red: 4.0,
        sys_floor_frac: 0.003,
        export_csv: false,
        write_outputs: false,
        force_include_star_id: None,
        detrend: false,
    };
    let (sum_raw, _) = reanalyze_archive(&arc_a, &cfg_raw).unwrap();
    let raw_floor = sum_raw.empirical_noise_bins[0].calibrated_sys_floor_frac;
    assert!(
        raw_floor > 0.020,
        "Un-detrended empirical floor must reflect >2% correlated jitter, got {raw_floor:.4}"
    );

    let cfg_det = ReanalyzeConfig {
        detrend: true,
        ..cfg_raw
    };
    let (sum_det, pkts_det) = reanalyze_archive(&arc_a, &cfg_det).unwrap();
    let det_floor = sum_det.empirical_noise_bins[0].calibrated_sys_floor_frac;
    assert!(
        det_floor < 0.008,
        "Early-pass SysRem must drop empirical floor from {raw_floor:.4} to <0.008, got {det_floor:.4}"
    );
    let p59 = pkts_det.iter().find(|p| p.star_id == 59).unwrap_or_else(|| {
        panic!(
            "Shallow FSPL star #59 missing with --detrend (raw_floor={raw_floor:.4}, det_floor={det_floor:.4}, var_cands={}, tr_cands={}, pkts={:?})",
            sum_det.variable_candidates_found,
            sum_det.transit_candidates_found,
            pkts_det.iter().map(|p| (p.star_id, &p.classification, &p.vetting_status, p.confidence.as_deref())).collect::<Vec<_>>()
        )
    });
    assert_eq!(p59.classification, "microlensing_candidate");
    assert_eq!(p59.vetting_status, "PASS");
    let _ = fs::remove_dir_all(&dir_a);

    // Part B: Synchronized start-of-visit settling ramp (`ep=3..10`, 18 stars in a 60-star,
    // 100-epoch M13-like archive) + 1 genuine isolated mid-visit FSPL lens (#59 at `ep=55..62`).
    // All 18 synchronized `ep=3..10` ramps MUST be vetoed while isolated lens #59 stays PASS!
    let dir_b = std::env::temp_dir().join(format!("roman_m13_sync_veto_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir_b);
    let arc_b = RomanArchive::open_or_create(&dir_b).unwrap();
    let n_stars_b = 60usize;
    let n_epochs_b = 100usize;
    let span_b = 16.0f64;

    let cat_b: Vec<ArchiveStar> = (0..n_stars_b)
        .map(|id| ArchiveStar {
            id,
            x_ref: 300.0 + (id % 10) as f64 * 360.0,
            y_ref: 300.0 + (id / 10) as f64 * 520.0,
            ra_deg: Some(250.4 + (id % 10) as f64 * 0.01),
            dec_deg: Some(36.4 + (id / 10) as f64 * 0.01),
            ref_flux_r15: 750.0,
            ref_flux_r25: 1000.0,
            ref_flux_r35: 1050.0,
            ref_snr: 140.0,
            fwhm_px: 2.0,
            sharpness: 0.72,
            roundness: 0.02,
            psf_chi2: 1.0,
            is_extended: false,
        })
        .collect();
    let cat_dig_b = arc_b.save_catalog(&cat_b).unwrap();
    let prof_b = ExtractionProfile::default();
    let mut man_b = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: "0.3.0".into(),
        profile_digest: prof_b.digest(),
        extraction_profile: prof_b,
        detector: Some("WFI14".into()),
        filter: Some("F146".into()),
        master_obs_id: "m13_ep0".into(),
        pixel_scale_arcsec: 0.11,
        pixel_area_sr: 2.84e-13,
        ra_v1: Some(250.4),
        dec_v1: Some(36.4),
        catalog_digest: cat_dig_b,
        master_stars_count: n_stars_b,
        total_detected_ref_stars: n_stars_b,
        stamps_archived: false,
        stamp_size: 0,
        transients_archived: false,
        ref_frame_digest: None,
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
        snapshot_digest: String::new(),
        raw_bytes_ingested_total: 0,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };
    for ei in 0..n_epochs_b {
        let t = ei as f64 * (span_b / (n_epochs_b - 1) as f64);
        let mut recs = Vec::with_capacity(n_stars_b);
        for id in 0..n_stars_b {
            let mut rel = 1.0f64;
            if id < 18 && (3..=10).contains(&ei) {
                // Synchronized +25% start-of-visit settling hump across 18 distinct stars!
                rel = 1.25;
            } else if id == 59 {
                rel = paczynski_amp_fs(t, 9.5, 0.35, 0.85, 1.5);
            }
            let f = (1000.0 * rel) as f32;
            recs.push(RawStarEpoch {
                flux_r15: f * 0.75,
                err_r15: 4.0,
                flux_r25: f,
                err_r25: 5.0,
                flux_r35: f * 1.05,
                err_r35: 6.0,
                flux_psf: f,
                err_psf: 5.0,
                flux_dia: f - 1000.0,
                err_dia: 5.0,
                sky_bg: 8.0,
                sky_rms: 0.5,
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
            });
        }
        let obs_id = format!("m13_ep{ei:03}");
        let (ef, psha, asha) = arc_b.save_epoch_records(&obs_id, &recs).unwrap();
        man_b.epochs.push(ArchiveEpochEntry {
            obs_id,
            source_uri: format!("s3://test/m13_{ei}"),
            start_time: format!("2026-11-04T{:02}:{:02}:00Z", ei / 6, (ei % 6) * 10),
            mid_time: None,
            exp_time_s: Some(70.0),
            hours_since_start: t,
            filter: Some("F146".into()),
            detector: Some("WFI14".into()),
            conversion_megajanskys: Some(0.20),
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
            affine: Default::default(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.01,
            matched_align_stars: n_stars_b,
            alignment_accepted: true,
            global_sky_bg: 8.0,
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
    arc_b.save_manifest(&mut man_b).unwrap();

    let cfg_b = ReanalyzeConfig {
        aperture: ApertureChoice::R25,
        top_candidates: 0,
        min_chi2_red: 4.0,
        sys_floor_frac: 0.003,
        export_csv: false,
        write_outputs: false,
        force_include_star_id: None,
        detrend: false,
    };
    let (_sum_b, pkts_b) = reanalyze_archive(&arc_b, &cfg_b).unwrap();
    let pass_sync = pkts_b
        .iter()
        .filter(|p| p.star_id < 18 && p.vetting_status == "PASS")
        .count();
    assert_eq!(
        pass_sync, 0,
        "All 18 synchronized start-of-visit ep=3..10 settling ramps must be vetoed!"
    );
    let p_iso = pkts_b
        .iter()
        .find(|p| p.star_id == 59)
        .expect("Isolated mid-visit FSPL lens #59 must be preserved");
    assert_eq!(p_iso.vetting_status, "PASS");
    assert_eq!(p_iso.classification, "microlensing_candidate");
    let _ = fs::remove_dir_all(&dir_b);
}
