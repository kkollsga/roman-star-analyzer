use roman_star_analyzer::archive::{ArchiveStar, RawStarEpoch};
use roman_star_analyzer::imgdb::{build_rci1_side_by_side_cutouts, encode_rci1, RciReader};
use roman_star_analyzer::io::asdf::{AsdfScienceImage, AsdfWcs};
use roman_star_analyzer::tsdb::{encode_rcts1, RctsEpochMeta, RctsReader};
use std::fs;
use std::time::Instant;

#[test]
fn rcts1_delta_compression_exact_escape_and_sub_ms_seek() {
    let n_stars = 2_000;
    let n_epochs = 120;

    let catalog: Vec<ArchiveStar> = (0..n_stars)
        .map(|id| ArchiveStar {
            id,
            x_ref: 100.0 + (id % 50) as f64,
            y_ref: 100.0 + (id / 50) as f64,
            ra_deg: Some(268.5),
            dec_deg: Some(-28.6),
            ref_flux_r15: 80.0,
            ref_flux_r25: 100.0,
            ref_flux_r35: 110.0,
            ref_snr: 120.0,
            fwhm_px: 2.0,
            sharpness: 0.7,
            roundness: 0.0,
            psf_chi2: 1.0,
            is_extended: false,
        })
        .collect();

    let epochs: Vec<RctsEpochMeta> = (0..n_epochs)
        .map(|ei| RctsEpochMeta {
            hours_since_start: ei as f64 * 0.25,
            zeropoint_r25: 1.0,
            align_rms_px: 0.04,
            flags: 1,
        })
        .collect();

    let mut epoch_records = Vec::with_capacity(n_epochs);
    for ei in 0..n_epochs {
        let mut recs = Vec::with_capacity(n_stars);
        for sid in 0..n_stars {
            // Star #777 has a 2% transit dip at epoch 30 AND a massive 12.5x microlensing spike at epoch 80!
            let mult = if sid == 777 && ei == 30 {
                0.98
            } else if sid == 777 && ei == 80 {
                12.5
            } else {
                1.0 + (((sid + ei) % 5) as f32 - 2.0) * 0.001
            };
            recs.push(RawStarEpoch {
                flux_r15: 80.0 * mult,
                flux_r25: 100.0 * mult,
                flux_r35: 110.0 * mult,
                err_r15: 0.6,
                err_r25: 0.7,
                err_r35: 0.9,
                sky_bg: 1.0,
                sky_rms: 0.2,
                dx_px: 0.02,
                dy_px: -0.03,
                dq_r15: 0,
                dq_r25: 0,
                dq_r35: 0,
                flags: RawStarEpoch::FLAG_IN_BOUNDS
                    | RawStarEpoch::FLAG_CLEAN_R15
                    | RawStarEpoch::FLAG_CLEAN_R25
                    | RawStarEpoch::FLAG_CLEAN_R35,
                ..Default::default()
            });
        }
        epoch_records.push(recs);
    }

    let (bytes, _sha, esc_count, _blocks) =
        encode_rcts1(&catalog, &epochs, &epoch_records, 512).unwrap();
    assert_eq!(esc_count, 1, "exactly 1 >327% escape record expected");
    let bps = bytes.len() as f64 / (n_stars * n_epochs) as f64;
    assert!(
        bps < 6.0,
        "Expected < 6 B/star-epoch on quiet+variable mix, got {bps:.2}"
    );

    let path = std::env::temp_dir().join("roman_rcts1_test.rcts1");
    fs::write(&path, &bytes).unwrap();

    let mut reader = RctsReader::open(&path).unwrap();
    let t0 = Instant::now();
    let ts = reader.load_star(777).unwrap();
    let ms = t0.elapsed().as_secs_f64() * 1000.0;

    assert_eq!(ts.points.len(), n_epochs);
    assert!((ts.points[30].rel_r25 - 0.98).abs() < 0.0005);
    assert!((ts.points[80].rel_r25 - 12.5).abs() < 0.01);
    assert!((ts.points[30].dx_px - 0.02).abs() < 0.015);
    assert!((ts.points[30].dy_px - (-0.03)).abs() < 0.015);
    assert!(ms < 25.0, "Single-star seek took {ms:.2} ms");

    let _ = fs::remove_file(&path);
}

#[test]
fn rci1_tiled_image_store_seeks_only_overlapping_tiles_and_builds_side_by_side() {
    let w = 1024;
    let h = 1024;
    let mut data = vec![2.5f32; w * h];
    // Inject a clean Gaussian star at (512, 512)
    let sigma = 1.0f64;
    let flux = 500.0f64;
    let peak = flux / (2.0 * std::f64::consts::PI * sigma * sigma);
    for y in 504..=520 {
        for x in 504..=520 {
            let dx = x as f64 - 512.0;
            let dy = y as f64 - 512.0;
            data[y * w + x] += (peak * (-(dx * dx + dy * dy) / (2.0 * sigma * sigma)).exp()) as f32;
        }
    }

    let wcs = AsdfWcs::FitsTan {
        crpix: [512.0, 512.0],
        crval: [268.5, -28.6],
        cdelt: [-0.11 / 3600.0, 0.11 / 3600.0],
        pc: [[1.0, 0.0], [0.0, 1.0]],
    };
    let img = AsdfScienceImage {
        width: w,
        height: h,
        data,
        dumo: None,
        err: None,
        weight: None,
        dq: None,
        filter: Some("F146".into()),
        detector: Some("WFI01".into()),
        ra_v1: Some(268.5),
        dec_v1: Some(-28.6),
        spacecraft_xyz_km: None,
        spacecraft_vxyz_kms: None,
        ephemeris_reference_frame: None,
        ephemeris_time: None,
        ephemeris_type: None,
        start_time: None,
        mid_time: None,
        end_time: None,
        pixel_area_sr: Some(2.84e-13),
        conversion_megajanskys: Some(1.0),
        is_level2: true,
        original_unit: "MJy/sr".into(),
        wcs: Some(wcs),
    };

    let (rci_bytes, _sha, tile_count) = encode_rci1(&img, "syn_obs_0001", 256).unwrap();
    assert_eq!(tile_count, 16);
    assert!(
        rci_bytes.len() * 4 < w * h * 4,
        "RCI1 should compress significantly vs raw float32"
    );

    let path = std::env::temp_dir().join("roman_rci1_test.rci1");
    fs::write(&path, &rci_bytes).unwrap();

    let mut reader = RciReader::open(&path).unwrap();
    let patch = reader
        .extract_tangent_cutout(268.5, -28.6, 61, 0.11)
        .unwrap();
    assert_eq!(patch.len(), 61 * 61);
    // Target (512, 512) sits at the junction of 4 tiles (out of 16 total).
    assert!(
        reader.tiles_loaded() <= 4,
        "Expected <=4 tiles loaded out of 16, got {}",
        reader.tiles_loaded()
    );
    // Center pixel should hold the bright star peak.
    assert!(patch[30 * 61 + 30] > 50.0);

    let nearby = vec![ArchiveStar {
        id: 0,
        x_ref: 512.0,
        y_ref: 512.0,
        ra_deg: Some(268.5),
        dec_deg: Some(-28.6),
        ref_flux_r15: 420.0,
        ref_flux_r25: 500.0,
        ref_flux_r35: 510.0,
        ref_snr: 200.0,
        fwhm_px: 2.35,
        sharpness: 0.7,
        roundness: 0.0,
        psf_chi2: 1.0,
        is_extended: false,
    }];
    let panels = build_rci1_side_by_side_cutouts(&path, 268.5, -28.6, &nearby, 61).unwrap();
    assert_eq!(panels.len(), 3);
    assert!(panels[0].survey.contains("Original"));
    assert!(panels[1].survey.contains("Extracted Model"));
    assert!(panels[2].survey.contains("Residual"));
    assert!(panels[0]
        .data_uri
        .as_ref()
        .unwrap()
        .starts_with("data:image/png;base64,"));

    let _ = fs::remove_file(&path);
}

#[test]
fn rcts2_streaming_pack_preserves_psf_dia_and_sub_mmag_precision() {
    use roman_star_analyzer::archive::{
        ApertureChoice, ArchiveEpochEntry, ArchiveManifest, ExtractionProfile, RomanArchive,
        ARCHIVE_SCHEMA_VERSION,
    };
    use roman_star_analyzer::tsdb::{
        invalidate_rcts2, pack_archive_to_rcts2_streaming, rcts2_matches_manifest, Rcts2Reader,
    };

    let tmp = std::env::temp_dir().join(format!("roman_rcts2_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let arc = RomanArchive::open_or_create(&tmp).unwrap();

    let n_stars = 160usize;
    let n_epochs = 24usize;
    let catalog: Vec<ArchiveStar> = (0..n_stars)
        .map(|id| ArchiveStar {
            id,
            x_ref: 100.0 + (id % 16) as f64 * 20.0,
            y_ref: 100.0 + (id / 16) as f64 * 20.0,
            ra_deg: Some(80.5 + id as f64 * 1e-4),
            dec_deg: Some(-69.3 - id as f64 * 1e-4),
            ref_flux_r15: 800.0,
            ref_flux_r25: 1000.0,
            ref_flux_r35: 1050.0,
            ref_snr: 400.0,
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

    for ei in 0..n_epochs {
        let obs_id = format!("ep_{ei:03}");
        let recs: Vec<RawStarEpoch> = (0..n_stars)
            .map(|id| {
                // Star #80 has a tiny 0.08% (800 ppm) transit at epochs 8..12 with 0.05% (500 ppm) error!
                let mult = if id == 80 && (8..12).contains(&ei) {
                    0.9992f32
                } else {
                    1.0f32
                };
                RawStarEpoch {
                    flux_r15: 800.0 * mult,
                    flux_r25: 1000.0 * mult,
                    flux_r35: 1050.0 * mult,
                    err_r15: 0.4,
                    err_r25: 0.5, // 0.05% = 500 ppm (far below 0.6% floor!)
                    err_r35: 0.6,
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
                    err_psf: 0.45,
                    flux_dia: 975.0 * mult,
                    err_dia: 0.42,
                }
            })
            .collect();
        let (ef, psha, asha) = arc.save_epoch_records(&obs_id, &recs).unwrap();
        manifest.epochs.push(ArchiveEpochEntry {
            obs_id,
            source_uri: format!("local://ep_{ei:03}.asdf"),
            start_time: format!("2026-11-29T{:02}:00:00Z", ei % 24),

            mid_time: None,

            exp_time_s: None,
            hours_since_start: ei as f64 * 0.5,
            filter: Some("F146".into()),
            detector: Some("WFI04".into()),
            conversion_megajanskys: Some(0.215),
            raw_bytes: 4000,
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

    let report = pack_archive_to_rcts2_streaming(&arc, 64).unwrap();
    assert_eq!(report.star_count, n_stars);
    assert_eq!(report.epoch_count, n_epochs);
    assert_eq!(report.block_count, 3);
    assert!(rcts2_matches_manifest(&arc, &manifest));

    let mut rdr = Rcts2Reader::open(&tmp.join("timeseries.rcts2")).unwrap();
    let (s0, block1) = rdr.read_block(1).unwrap();
    assert_eq!(s0, 64);
    let star80 = &block1[80 - 64];
    assert_eq!(star80.len(), n_epochs);
    // Verify sub-mmag flux & error preservation across r25, PSF, and DIA (NO 0.6% floor!)
    assert!((star80[10].flux(ApertureChoice::R25) - 999.2).abs() < 0.05);
    assert!((star80[10].err(ApertureChoice::R25) - 0.5).abs() < 0.01);
    assert!((star80[10].flux(ApertureChoice::Psf) - 980.0 * 0.9992).abs() < 0.1);
    assert!((star80[10].flux(ApertureChoice::Dia) - 975.0 * 0.9992).abs() < 0.1);
    assert!((star80[10].err(ApertureChoice::Dia) - 0.42).abs() < 0.01);
    assert!(star80[10].dq_clean(ApertureChoice::Dia));

    // Truncating timeseries.rcts2 by 1 byte must immediately fail `rcts2_matches_manifest`!
    drop(rdr);
    let rcts_file = tmp.join("timeseries.rcts2");
    let orig_len = fs::metadata(&rcts_file).unwrap().len();
    let f = fs::OpenOptions::new().write(true).open(&rcts_file).unwrap();
    f.set_len(orig_len - 1).unwrap();
    assert!(!rcts2_matches_manifest(&arc, &manifest));

    invalidate_rcts2(&arc);
    assert!(!rcts2_matches_manifest(&arc, &manifest));
    let _ = fs::remove_dir_all(&tmp);
}
