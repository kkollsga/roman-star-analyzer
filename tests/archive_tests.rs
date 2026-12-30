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
            affine: Affine2D::identity(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.05,
            matched_align_stars: 40,
            alignment_accepted: true,
            global_sky_bg: 10.0,
            zeropoint_r25_est: zp_true as f64,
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
            affine: Affine2D::identity(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.0,
            matched_align_stars: n_stars,
            alignment_accepted: true,
            global_sky_bg: 10.0,
            zeropoint_r25_est: 1.0,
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
            affine: Affine2D::identity(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.05,
            matched_align_stars: n_stars,
            alignment_accepted: true,
            global_sky_bg: 10.0,
            zeropoint_r25_est: 1.0,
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
            affine: Affine2D::identity(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.05,
            matched_align_stars: n_stars,
            alignment_accepted: true,
            global_sky_bg: 10.0,
            zeropoint_r25_est: 1.0,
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
            affine: Affine2D::identity(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.01,
            matched_align_stars: stars.len(),
            alignment_accepted: true,
            global_sky_bg: 10.0,
            zeropoint_r25_est: 1.0,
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
