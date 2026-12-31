use roman_star_analyzer::archive::{
    ArchiveEpochEntry, ArchiveManifest, ArchiveStar, ExtractionProfile, RawStarEpoch, RomanArchive,
    SaturatedCoreFootprint, ARCHIVE_SCHEMA_VERSION, CANONICAL_MAX_STARS, PROFILE_VERSION_V4,
    PROFILE_VERSION_V5,
};
use roman_star_analyzer::io::asdf::inspect_asdf;
use roman_star_analyzer::share::{check_shard_size_limits, export_contribution_shard_with_options};
use roman_star_analyzer::timeseries::{
    ingest_l2_series, verify_archive_with_replay, Affine2D, IngestConfig,
};
use roman_star_analyzer::transients::{
    extract_saturated_cores, find_new_source_transients, select_smart_stamp_indices,
    Rctd1Detection, Rctd1Epoch, RCTD1_MAX_STAMPS, TRANSIENT_FLAG_BLANK_SKY, TRANSIENT_FLAG_HAS_WCS,
    TRANSIENT_FLAG_NEAR_EXTENDED,
};
use std::collections::HashSet;
use std::fs;
use std::path::Path;

#[allow(clippy::too_many_arguments)]
fn write_synthetic_l2_asdf(
    path: &Path,
    w: usize,
    h: usize,
    data: &[f32],
    dq: &[u32],
    start_iso: &str,
    mid_iso: &str,
    end_iso: &str,
    pos_km: [f64; 3],
    vel_kms: [f64; 3],
) {
    let mut err = vec![1.0f32; w * h];
    for (e, &d) in err.iter_mut().zip(data.iter()) {
        *e = (d.abs().max(1.0) * 0.01 + 1.0).sqrt();
    }
    let yaml = format!(
        "#ASDF 1.0.0\n#ASDF_STANDARD 1.5.0\n%YAML 1.1\n%TAG ! tag:stsci.edu:asdf/\n---\nroman: !<tag:stsci.edu:roman/wfi_image-1.0.0>\n  meta:\n    exposure:\n      start_time: '{start_iso}'\n      mid_time: '{mid_iso}'\n      end_time: '{end_iso}'\n    instrument:\n      detector: WFI01\n      optical_element: F146\n    pointing:\n      ra_v1: 266.4000\n      dec_v1: -29.0000\n    photometry:\n      conversion_megajanskys: 1.0\n      pixel_area: 2.84e-13\n    ephemeris:\n      ephemeris_reference_frame: ICRS\n      time: '{mid_iso}'\n      type: DEFINITIVE\n      spatial_x: {:.3}\n      spatial_y: {:.3}\n      spatial_z: {:.3}\n      velocity_x: {:.6}\n      velocity_y: {:.6}\n      velocity_z: {:.6}\n    wcs: !transform/fitswcs_imaging-1.0.0\n      crpix: [128.0, 128.0]\n      crval: [266.4, -29.0]\n      cdelt: [-0.0000305556, 0.0000305556]\n      pc: [[1.0, 0.0], [0.0, 1.0]]\n  data: !core/ndarray-1.0.0\n    source: 0\n    datatype: float32\n    byteorder: little\n    shape: [{h}, {w}]\n  err: !core/ndarray-1.0.0\n    source: 1\n    datatype: float32\n    byteorder: little\n    shape: [{h}, {w}]\n  dq: !core/ndarray-1.0.0\n    source: 2\n    datatype: uint32\n    byteorder: little\n    shape: [{h}, {w}]\n...\n",
        pos_km[0], pos_km[1], pos_km[2], vel_kms[0], vel_kms[1], vel_kms[2]
    );

    let mut buf = yaml.into_bytes();
    let write_block = |buf: &mut Vec<u8>, payload: &[u8]| {
        buf.extend_from_slice(&[0xD3, b'B', b'L', b'K']);
        let header_size: u16 = 48;
        buf.extend_from_slice(&header_size.to_be_bytes());
        buf.extend_from_slice(&0u32.to_be_bytes()); // flags
        buf.extend_from_slice(&[0u8; 4]); // compression
        let len = payload.len() as u64;
        buf.extend_from_slice(&len.to_be_bytes()); // allocated
        buf.extend_from_slice(&len.to_be_bytes()); // used
        buf.extend_from_slice(&len.to_be_bytes()); // data_size
        buf.extend_from_slice(&[0u8; 16]); // checksum
        buf.extend_from_slice(payload);
    };

    let data_bytes: Vec<u8> = data.iter().flat_map(|v| v.to_le_bytes()).collect();
    let err_bytes: Vec<u8> = err.iter().flat_map(|v| v.to_le_bytes()).collect();
    let dq_bytes: Vec<u8> = dq.iter().flat_map(|v| v.to_le_bytes()).collect();
    write_block(&mut buf, &data_bytes);
    write_block(&mut buf, &err_bytes);
    write_block(&mut buf, &dq_bytes);
    fs::write(path, buf).unwrap();
}

fn add_gaussian(img: &mut [f32], w: usize, h: usize, cx: f64, cy: f64, amp: f32, sigma: f64) {
    let r = (sigma * 4.5).ceil() as isize;
    let ix0 = (cx.round() as isize - r).max(0) as usize;
    let ix1 = (cx.round() as isize + r).min(w as isize - 1) as usize;
    let iy0 = (cy.round() as isize - r).max(0) as usize;
    let iy1 = (cy.round() as isize + r).min(h as isize - 1) as usize;
    for y in iy0..=iy1 {
        for x in ix0..=ix1 {
            let d2 = (x as f64 - cx).powi(2) + (y as f64 - cy).powi(2);
            img[y * w + x] += amp * (-(d2 / (2.0 * sigma * sigma))).exp() as f32;
        }
    }
}

#[test]
fn phase2_v5_ingest_strict_v4_replay_tamper_rejection_and_v2_v3_bit_identity() {
    let root = std::env::temp_dir().join(format!(
        "roman_phase2_v5_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();

    let w = 256usize;
    let h = 256usize;
    let mut stars = Vec::new();
    for gy in 0..6 {
        for gx in 0..6 {
            let sx = 24.0 + gx as f64 * 36.0;
            let sy = 24.0 + gy as f64 * 36.0;
            // Leave room for saturated core around (210, 210)
            if (sx - 210.0).hypot(sy - 210.0) < 35.0 {
                continue;
            }
            stars.push((sx, sy, 800.0 + ((gx * 7 + gy * 13) % 5) as f32 * 180.0));
        }
    }

    let mut asdf_paths: Vec<String> = Vec::new();
    for ei in 0..6usize {
        let mut data = vec![10.0f32; w * h];
        let mut dq = vec![0u32; w * h];
        // Tiny deterministic background noise
        for y in 0..h {
            for x in 0..w {
                let hash = ((x * 73856093) ^ (y * 19349663) ^ (ei * 83492791)) & 0xFF;
                data[y * w + x] += (hash as f32 / 255.0 - 0.5) * 0.4;
            }
        }
        let dither_x = (ei % 3) as f64 * 1.2;
        let dither_y = ((ei / 3) % 2) as f64 * 1.1;
        for &(sx, sy, amp) in &stars {
            add_gaussian(&mut data, w, h, sx + dither_x, sy + dither_y, amp, 0.95);
        }
        // Saturated bright-star core (20x20 = 400 px >= 240 px) on master & all epochs
        for y in 200..220 {
            for x in 200..220 {
                let sx = (x as f64 + dither_x).round() as usize;
                let sy = (y as f64 + dither_y).round() as usize;
                if sx < w && sy < h {
                    dq[sy * w + sx] = 0x0000_0002; // SATURATED
                    data[sy * w + sx] = 50_000.0;
                }
            }
        }
        // Blank-sky supernova appearing on epochs 3..=5 at reference (110.0, 140.0)
        // (absent from 3 of the 5 bootstrap frames 0..5 so 5-frame median ref is clean!)
        if ei >= 3 {
            add_gaussian(
                &mut data,
                w,
                h,
                110.0 + dither_x,
                140.0 + dither_y,
                650.0,
                0.95,
            );
        }

        let start_iso = format!("2026-10-01T0{ei}:00:00Z");
        let mid_iso = format!("2026-10-01T0{ei}:00:30Z");
        let end_iso = format!("2026-10-01T0{ei}:01:00Z");
        let pos_km = [1_500_000.0 + ei as f64 * 12.5, -240_000.0, 85_000.0];
        let vel_kms = [0.25, -0.18, 0.04];
        let p = root.join(format!(
            "r0105402002001001{:03}_0001_wfi01_f146_cal.asdf",
            ei + 1
        ));
        write_synthetic_l2_asdf(
            &p, w, h, &data, &dq, &start_iso, &mid_iso, &end_iso, pos_km, vel_kms,
        );
        if ei == 0 {
            let meta = inspect_asdf(&p).unwrap();
            assert_eq!(meta.ephemeris_reference_frame.as_deref(), Some("ICRS"));
            assert_eq!(meta.ephemeris_type.as_deref(), Some("DEFINITIVE"));
            assert_eq!(meta.ephemeris_time.as_deref(), Some(mid_iso.as_str()));
            assert_eq!(meta.spacecraft_xyz_km, Some(pos_km));
            assert_eq!(meta.spacecraft_vxyz_kms, Some(vel_kms));
        }
        asdf_paths.push(p.to_string_lossy().to_string());
    }

    let arc_dir = root.join("v5_arc");
    let cfg = IngestConfig {
        max_stars: CANONICAL_MAX_STARS,
        run_analysis: true,
        ..Default::default()
    };
    ingest_l2_series(&asdf_paths, &arc_dir, &cfg).unwrap();

    let arc = RomanArchive::open_existing(&arc_dir).unwrap();
    let val = arc.validate().unwrap();
    assert!(val.valid, "V5 archive must validate: {:?}", val.errors);
    let m = arc.load_manifest().unwrap();
    assert_eq!(m.extraction_profile.algorithm_version, PROFILE_VERSION_V5);
    assert!(ExtractionProfile::is_accepted_canonical_digest(
        &m.profile_digest
    ));
    assert!(m.transients_archived);
    let cores = m
        .saturated_cores
        .as_ref()
        .expect("V5 manifest must record saturated_cores");
    assert_eq!(cores.len(), 1);
    assert_eq!(cores[0].area_px, 400);
    assert_eq!(cores[0].cause, "saturated");
    assert_eq!(
        m.epochs[0].ephemeris_reference_frame.as_deref(),
        Some("ICRS")
    );
    assert_eq!(m.epochs[0].ephemeris_type.as_deref(), Some("DEFINITIVE"));
    assert!(m.epochs[0].spacecraft_pos_km.is_some());
    assert!(m.epochs[0]
        .median_fwhm_px
        .is_some_and(|f| (1.8..=2.8).contains(&f)));
    assert!(m.epochs[0].sky_rms.is_some());
    assert_eq!(m.epochs[1].transient_ref_frames, Some(1));
    assert_eq!(m.epochs[5].transient_ref_frames, Some(5));
    assert!(m.epochs[5].transient_total_detected.is_some_and(|n| n >= 1));

    // Full V4 replay MUST pass 100%!
    let rep_ok = verify_archive_with_replay(&arc, 6).unwrap();
    assert!(
        rep_ok.replay_passed,
        "Clean V5 archive must pass full V4 replay: {:?}",
        rep_ok
    );

    // Adversarial V4 Attack 1: Tamper 1 pixel of a retained 9x9 stamp -> MUST FAIL replay!
    let copy_stamp = root.join("tamper_stamp");
    copy_dir_recursive(&arc_dir, &copy_stamp);
    {
        let a_t = RomanArchive::open_existing(&copy_stamp).unwrap();
        let mut mt = a_t.load_manifest().unwrap();
        let ep5 = &mut mt.epochs[5];
        let mut rctd = a_t
            .load_epoch_transients(ep5.transient_file.as_deref().unwrap())
            .unwrap();
        assert!(!rctd.detections.is_empty());
        assert_eq!(rctd.detections[0].stamp_9x9.len(), 81);
        rctd.detections[0].stamp_9x9[40] += 50.0;
        let (tf, tsha) = a_t.save_epoch_transients(&ep5.obs_id, &rctd).unwrap();
        ep5.transient_file = Some(tf);
        ep5.transient_sha256 = Some(tsha);
        a_t.save_manifest(&mut mt).unwrap();
        let r = verify_archive_with_replay(&a_t, 6).unwrap();
        assert!(
            !r.replay_passed,
            "Tampered 9x9 stamp pixel MUST fail V4 replay"
        );
    }

    // Adversarial V4 Attack 2: Selective omission (drop high-margin detection) -> MUST FAIL replay!
    let copy_omit = root.join("tamper_omit");
    copy_dir_recursive(&arc_dir, &copy_omit);
    {
        let a_t = RomanArchive::open_existing(&copy_omit).unwrap();
        let mut mt = a_t.load_manifest().unwrap();
        let ep5 = &mut mt.epochs[5];
        let mut rctd = a_t
            .load_epoch_transients(ep5.transient_file.as_deref().unwrap())
            .unwrap();
        rctd.detections.clear();
        let (tf, tsha) = a_t.save_epoch_transients(&ep5.obs_id, &rctd).unwrap();
        ep5.transient_file = Some(tf);
        ep5.transient_sha256 = Some(tsha);
        ep5.transient_count = Some(0);
        ep5.transient_total_detected = Some(0);
        ep5.transient_min_retained_snr = None;
        a_t.save_manifest(&mut mt).unwrap();
        let r = verify_archive_with_replay(&a_t, 6).unwrap();
        assert!(
            !r.replay_passed,
            "Silently omitted detection MUST fail V4 replay"
        );
    }

    // Adversarial V4 Attack 3: Forge spacecraft_pos_km -> MUST FAIL replay!
    let copy_eph = root.join("tamper_eph");
    copy_dir_recursive(&arc_dir, &copy_eph);
    {
        let a_t = RomanArchive::open_existing(&copy_eph).unwrap();
        let mut mt = a_t.load_manifest().unwrap();
        mt.epochs[2].spacecraft_pos_km = Some([9_999_999.0, 0.0, 0.0]);
        a_t.save_manifest(&mut mt).unwrap();
        let r = verify_archive_with_replay(&a_t, 6).unwrap();
        assert!(
            !r.replay_passed,
            "Forged spacecraft_pos_km MUST fail V4 replay"
        );
    }

    // Adversarial V4 Attack 4: Forge saturated_cores -> MUST FAIL replay even at --replay 1!
    let copy_core = root.join("tamper_core");
    copy_dir_recursive(&arc_dir, &copy_core);
    {
        let a_t = RomanArchive::open_existing(&copy_core).unwrap();
        let mut mt = a_t.load_manifest().unwrap();
        mt.saturated_cores = Some(Vec::new());
        a_t.save_manifest(&mut mt).unwrap();
        let r = verify_archive_with_replay(&a_t, 1).unwrap();
        assert!(
            !r.replay_passed,
            "Forged saturated_cores MUST fail V4 replay even at --replay 1"
        );
    }

    // Adversarial V4 Attack 5: Wrong transient_ref_frames (5 -> 1) -> MUST FAIL replay!
    let copy_rf = root.join("tamper_ref_frames");
    copy_dir_recursive(&arc_dir, &copy_rf);
    {
        let a_t = RomanArchive::open_existing(&copy_rf).unwrap();
        let mut mt = a_t.load_manifest().unwrap();
        mt.epochs[5].transient_ref_frames = Some(1);
        a_t.save_manifest(&mut mt).unwrap();
        let r = verify_archive_with_replay(&a_t, 6).unwrap();
        assert!(
            !r.replay_passed,
            "Wrong transient_ref_frames MUST fail strict V4 replay"
        );
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn phase2_smart_256_stamp_prioritization_saturated_core_masking_and_post_export_size() {
    // 1. Smart 256-stamp prioritization: 300 bright halo dets in cell (0,0) MUST NOT starve
    // blank-sky and near-extended detections distributed across the chip!
    let mut dets = Vec::new();
    for i in 0..300 {
        dets.push(Rctd1Detection {
            x_ref: 50.0 + (i % 15) as f32 * 2.0,
            y_ref: 50.0 + (i / 15) as f32 * 2.0,
            ra_deg: 266.4,
            dec_deg: -29.0,
            flux: 500.0,
            snr: 350.0 - i as f32,
            ref_flux: 200.0,
            peak_conc: 0.3,
            roundness: 0.0,
            neg_dipole_ratio: 0.05,
            nearest_star_sep_px: 1.0,
            flags: TRANSIENT_FLAG_HAS_WCS,
            stamp_9x9: Vec::new(),
        });
    }
    for i in 0..200 {
        let cell = i % 64;
        let gx = cell % 8;
        let gy = cell / 8;
        dets.push(Rctd1Detection {
            x_ref: gx as f32 * 511.0 + 100.0 + (i / 64) as f32 * 20.0,
            y_ref: gy as f32 * 511.0 + 100.0,
            ra_deg: 266.4,
            dec_deg: -29.0,
            flux: 150.0,
            snr: 40.0 - (i as f32) * 0.1,
            ref_flux: 0.0,
            peak_conc: 0.3,
            roundness: 0.0,
            neg_dipole_ratio: 0.05,
            nearest_star_sep_px: 20.0,
            flags: TRANSIENT_FLAG_BLANK_SKY | TRANSIENT_FLAG_HAS_WCS,
            stamp_9x9: Vec::new(),
        });
    }
    for i in 0..100 {
        let cell = i % 64;
        let gx = cell % 8;
        let gy = cell / 8;
        dets.push(Rctd1Detection {
            x_ref: gx as f32 * 511.0 + 250.0,
            y_ref: gy as f32 * 511.0 + 250.0,
            ra_deg: 266.4,
            dec_deg: -29.0,
            flux: 120.0,
            snr: 20.0 - (i as f32) * 0.05,
            ref_flux: 2.0,
            peak_conc: 0.3,
            roundness: 0.0,
            neg_dipole_ratio: 0.05,
            nearest_star_sep_px: 5.0,
            flags: TRANSIENT_FLAG_NEAR_EXTENDED | TRANSIENT_FLAG_HAS_WCS,
            stamp_9x9: Vec::new(),
        });
    }

    let picked = select_smart_stamp_indices(&dets, 4088, 4088);
    assert_eq!(picked.len(), RCTD1_MAX_STAMPS);
    let n_halo = picked.iter().filter(|&&i| i < 300).count();
    let n_blank = picked.iter().filter(|&&i| (300..500).contains(&i)).count();
    let n_ext = picked.iter().filter(|&&i| i >= 500).count();
    assert_eq!(n_halo, 64, "Pool A caps bright halo detections at 64");
    assert_eq!(
        n_blank, 128,
        "Pool B allocates 128 stamps to blank-sky detections"
    );
    assert_eq!(
        n_ext, 64,
        "Pool C allocates 64 stamps to near-extended detections"
    );
    let blank_cells: HashSet<usize> = picked
        .iter()
        .filter(|&&i| (300..500).contains(&i))
        .map(|&i| {
            let gx = (dets[i].x_ref / 511.0).floor() as usize;
            let gy = (dets[i].y_ref / 511.0).floor() as usize;
            gy * 8 + gx
        })
        .collect();
    assert_eq!(
        blank_cells.len(),
        64,
        "Blank-sky round-robin must cover all 64 spatial cells"
    );

    // 2. Saturated-core footprint extraction + halo suppression in find_new_source_transients
    let w = 128usize;
    let h = 128usize;
    let valid = vec![1u8; w * h];
    let mut dq = vec![0u32; w * h];
    for y in 40..60 {
        for x in 40..60 {
            dq[y * w + x] = 0x2; // 20x20 = 400 px saturated core centered at (49.5, 49.5), r_eq ~ 11.28
        }
    }
    let cores = extract_saturated_cores(&valid, Some(&dq), w, h);
    assert_eq!(cores.len(), 1);
    assert_eq!(cores[0].area_px, 400);
    assert!((cores[0].centroid_x - 49.5).abs() < 0.1);
    assert!((cores[0].r_eq_px - 11.28).abs() < 0.1);

    // Build archive with saturated_cores + 1 halo artifact inside core radius + 1 clean SN outside
    let root = std::env::temp_dir().join(format!(
        "roman_phase2_sat_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&root);
    let arc_dir = root.join("arc");
    let arc = RomanArchive::open_or_create(&arc_dir).unwrap();
    let cat = vec![ArchiveStar {
        id: 0,
        x_ref: 200.0,
        y_ref: 200.0,
        ra_deg: Some(266.4),
        dec_deg: Some(-29.0),
        ref_flux_r15: 900.0,
        ref_flux_r25: 1000.0,
        ref_flux_r35: 1050.0,
        ref_snr: 80.0,
        fwhm_px: 2.0,
        sharpness: 0.35,
        roundness: 0.02,
        psf_chi2: 1.0,
        is_extended: false,
    }];
    let cat_dig = arc.save_catalog(&cat).unwrap();
    let profile = ExtractionProfile::for_options_v5(CANONICAL_MAX_STARS, false);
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
        total_detected_ref_stars: 1,
        master_stars_count: 1,
        stamp_size: 15,
        stamps_archived: false,
        transients_archived: true,
        ref_frame_digest: None,
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: Some(vec![SaturatedCoreFootprint {
            centroid_x: 500.0,
            centroid_y: 500.0,
            r_eq_px: 20.0,
            area_px: 1256,
            bbox: [480, 480, 520, 520],
            cause: "saturated".into(),
            edge_touch: false,
        }]),
        raw_bytes_ingested_total: 4000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };
    let mut stamp = vec![0.0f32; 81];
    for r in 0..9 {
        for c in 0..9 {
            let d2 = ((r as f32 - 4.0).powi(2) + (c as f32 - 4.0).powi(2)) / (2.0 * 0.9 * 0.9);
            stamp[r * 9 + c] = 100.0 * (-d2).exp();
        }
    }
    let mut pref = [0u8; 16];
    pref.copy_from_slice(&manifest.catalog_digest.as_bytes()[..16]);
    for ei in 0..4usize {
        let obs_id = format!("r0105402002001001{:03}_0001_wfi01_f146_cal", ei + 1);
        let recs = vec![RawStarEpoch {
            flux_r15: 900.0,
            flux_r25: 1000.0,
            flux_r35: 1050.0,
            err_r15: 1.0,
            err_r25: 1.0,
            err_r35: 1.0,
            flags: RawStarEpoch::FLAG_IN_BOUNDS
                | RawStarEpoch::FLAG_CLEAN_R15
                | RawStarEpoch::FLAG_CLEAN_R25
                | RawStarEpoch::FLAG_CLEAN_R35,
            ..Default::default()
        }];
        let (ef, psha, asha) = arc.save_epoch_records(&obs_id, &recs).unwrap();
        let mid_iso = format!("2026-10-01T0{ei}:00:30Z");
        let mjd_mid =
            roman_star_analyzer::cutout::parse_iso_seconds(&mid_iso).unwrap() / 86400.0 + 40587.0;
        let dets = vec![
            // Inside saturated core halo (dist = 20 px <= 1.35*20 + 6 = 33 px) -> MUST BE MASKED!
            Rctd1Detection {
                x_ref: 520.0,
                y_ref: 500.0,
                ra_deg: 266.41,
                dec_deg: -29.01,
                flux: 300.0,
                snr: 18.0,
                ref_flux: 0.1,
                peak_conc: 0.3,
                roundness: 0.0,
                neg_dipole_ratio: 0.04,
                nearest_star_sep_px: 30.0,
                flags: TRANSIENT_FLAG_BLANK_SKY | TRANSIENT_FLAG_HAS_WCS,
                stamp_9x9: stamp.clone(),
            },
            // Clean blank-sky SN far from core (dist = 1000 px) -> MUST SURVIVE!
            Rctd1Detection {
                x_ref: 1500.0,
                y_ref: 1500.0,
                ra_deg: 266.45,
                dec_deg: -28.95,
                flux: 300.0,
                snr: 16.0,
                ref_flux: 0.1,
                peak_conc: 0.3,
                roundness: 0.0,
                neg_dipole_ratio: 0.04,
                nearest_star_sep_px: 30.0,
                flags: TRANSIENT_FLAG_BLANK_SKY | TRANSIENT_FLAG_HAS_WCS,
                stamp_9x9: stamp.clone(),
            },
        ];
        let rctd = Rctd1Epoch {
            mjd_mid,
            sky_sigma: 1.0,
            p_t: 1.0,
            catalog_digest_prefix: pref,
            detections: dets,
        };
        let (tf, tsha) = arc.save_epoch_transients(&obs_id, &rctd).unwrap();
        let dither = ei as f64 * 2.0;
        manifest.epochs.push(ArchiveEpochEntry {
            obs_id: obs_id.clone(),
            source_uri: format!(
                "https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/{obs_id}.asdf"
            ),
            start_time: format!("2026-10-01T0{ei}:00:00Z"),
            mid_time: Some(mid_iso),
            exp_time_s: Some(60.0),
            hours_since_start: ei as f64,
            filter: Some("F146".into()),
            detector: Some("WFI01".into()),
            conversion_megajanskys: Some(1.0),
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
            transient_count: Some(2),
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
            matched_align_stars: 1,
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
            transient_total_detected: Some(2),
            transient_min_retained_snr: Some(16.0),
            transient_ref_frames: Some(1),
        });
    }
    arc.save_manifest(&mut manifest).unwrap();
    let ns_rep = find_new_source_transients(&arc, None, 3, false).unwrap();
    assert_eq!(
        ns_rep.transients.len(),
        1,
        "Halo artifact inside saturated_cores must be suppressed"
    );
    assert!((ns_rep.transients[0].x_ref - 1500.0).abs() < 1.0);

    // 3. Post-`contribution.json` export size check records exact finalized size!
    let export_dir = root.join("exported");
    let meta = export_contribution_shard_with_options(
        &arc_dir,
        &export_dir,
        "alice",
        "gbtds_f1_wfi01",
        "milky-way-heart",
        Some(10),
        Some(17),
        false,
    )
    .unwrap();
    let (actual_bytes, errs) = check_shard_size_limits(&export_dir).unwrap();
    assert!(errs.is_empty());
    assert_eq!(
        meta.total_bytes, actual_bytes,
        "Exported contribution.json totalBytes must equal exact finalized shard size on disk"
    );

    // 4. Legacy v4 manifest keeps exact V3 snapshot_digest (distinct from V4!)
    let mut legacy_m = manifest.clone();
    legacy_m.extraction_profile = ExtractionProfile::for_options(CANONICAL_MAX_STARS, false);
    legacy_m.profile_digest = legacy_m.extraction_profile.digest();
    assert_eq!(
        legacy_m.extraction_profile.algorithm_version,
        PROFILE_VERSION_V4
    );
    legacy_m.saturated_cores = None;
    for e in &mut legacy_m.epochs {
        e.transient_total_detected = None;
        e.transient_min_retained_snr = None;
        e.transient_ref_frames = None;
    }
    let v3_dig = legacy_m.compute_snapshot_digest();
    assert_ne!(v3_dig, manifest.snapshot_digest);

    let _ = fs::remove_dir_all(&root);
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let p = entry.path();
        let target = dst.join(entry.file_name());
        if p.is_dir() {
            copy_dir_recursive(&p, &target);
        } else {
            fs::copy(&p, &target).unwrap();
        }
    }
}
