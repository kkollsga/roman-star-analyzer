use roman_star_analyzer::archive::{
    ArchiveEpochEntry, ArchiveManifest, ArchiveStar, ExtractionProfile, RawStarEpoch, RomanArchive,
    SaturatedCoreFootprint, ARCHIVE_SCHEMA_VERSION, CANONICAL_MAX_STARS, PROFILE_VERSION_V4,
    PROFILE_VERSION_V5,
};
use roman_star_analyzer::io::asdf::inspect_asdf;
use roman_star_analyzer::share::{
    build_community_inventory, check_shard_size_limits, export_contribution_shard_with_options,
    VerificationReceipt,
};
use roman_star_analyzer::timeseries::{
    ingest_l2_series, verify_archive_with_replay, Affine2D, IngestConfig,
};
use roman_star_analyzer::transients::{
    extract_saturated_cores, find_new_source_transients, link_movers_from_archive,
    select_smart_stamp_indices, Rctd1Detection, Rctd1Epoch, RCTD1_MAX_STAMPS,
    TRANSIENT_FLAG_BLANK_SKY, TRANSIENT_FLAG_HAS_WCS, TRANSIENT_FLAG_NEAR_EXTENDED,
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
        "#ASDF 1.0.0\n#ASDF_STANDARD 1.5.0\n%YAML 1.1\n%TAG ! tag:stsci.edu:asdf/\n---\nroman: !<tag:stsci.edu:roman/wfi_image-1.0.0>\n  meta:\n    exposure:\n      start_time: '{start_iso}'\n      mid_time: '{mid_iso}'\n      end_time: '{end_iso}'\n    instrument:\n      detector: WFI01\n      optical_element: F146\n    pointing:\n      ra_v1: 266.4000\n      dec_v1: -29.0000\n    photometry:\n      conversion_megajanskys: 1.0\n      pixel_area: 2.84e-13\n    ephemeris:\n      ephemeris_reference_frame: ICRS\n      time: '{mid_iso}'\n      type: DEFINITIVE\n      spatial_x: {:.10}\n      spatial_y: {:.10}\n      spatial_z: {:.10}\n      velocity_x: {:.10}\n      velocity_y: {:.10}\n      velocity_z: {:.10}\n    wcs: !transform/fitswcs_imaging-1.0.0\n      crpix: [128.0, 128.0]\n      crval: [266.4, -29.0]\n      cdelt: [-0.0000305556, 0.0000305556]\n      pc: [[1.0, 0.0], [0.0, 1.0]]\n  data: !core/ndarray-1.0.0\n    source: 0\n    datatype: float32\n    byteorder: little\n    shape: [{h}, {w}]\n  err: !core/ndarray-1.0.0\n    source: 1\n    datatype: float32\n    byteorder: little\n    shape: [{h}, {w}]\n  dq: !core/ndarray-1.0.0\n    source: 2\n    datatype: uint32\n    byteorder: little\n    shape: [{h}, {w}]\n...\n",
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
        let pos_km = [
            1_500_117.8810493585 + ei as f64 * 12.5,
            -240_000.0,
            85_000.0,
        ];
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
        use_dumo: false,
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

    // Adversarial V4 Attack 6 (Astra P0 #1): Profile downgrade v5 -> v4 while retaining Phase 2 fields!
    let copy_down = root.join("tamper_downgrade");
    copy_dir_recursive(&arc_dir, &copy_down);
    {
        let a_t = RomanArchive::open_existing(&copy_down).unwrap();
        let mut mt = a_t.load_manifest().unwrap();
        mt.extraction_profile = ExtractionProfile::for_options(CANONICAL_MAX_STARS, false);
        mt.profile_digest = mt.extraction_profile.digest();
        a_t.save_manifest(&mut mt).unwrap();
        let v = a_t.validate().unwrap();
        assert!(
            !v.valid,
            "Downgrading v5 -> v4 while keeping Phase 2 fields MUST fail validation"
        );
    }

    // Adversarial V4 Attack 7 (Astra P0 #2): Entire transient channel omitted on non-master epoch!
    let copy_drop_ch = root.join("tamper_drop_channel");
    copy_dir_recursive(&arc_dir, &copy_drop_ch);
    {
        let a_t = RomanArchive::open_existing(&copy_drop_ch).unwrap();
        let mut mt = a_t.load_manifest().unwrap();
        let ep5 = &mut mt.epochs[5];
        ep5.transient_file = None;
        ep5.transient_sha256 = None;
        ep5.transient_count = None;
        ep5.transient_total_detected = None;
        ep5.transient_min_retained_snr = None;
        ep5.transient_ref_frames = None;
        a_t.save_manifest(&mut mt).unwrap();
        let v = a_t.validate().unwrap();
        assert!(
            !v.valid,
            "Omitting entire transient channel on a V5 non-master epoch MUST fail validation"
        );
    }

    // Adversarial V4 Attack 8 (Astra P0 #3): High-SNR omission keeping original total & min_snr!
    let copy_sneaky_omit = root.join("tamper_sneaky_omit");
    copy_dir_recursive(&arc_dir, &copy_sneaky_omit);
    {
        let a_t = RomanArchive::open_existing(&copy_sneaky_omit).unwrap();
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
        // Keep original transient_total_detected & transient_min_retained_snr!
        a_t.save_manifest(&mut mt).unwrap();
        let r = verify_archive_with_replay(&a_t, 6).unwrap();
        assert!(
            !r.replay_passed,
            "High-SNR omission with retained total/min_snr MUST fail strict V4 replay"
        );
    }

    // Adversarial V4 Attack 9 (Astra P0 #4): Manifest epoch reordering MUST NOT steer --replay 1!
    let copy_reord = root.join("tamper_reorder");
    copy_dir_recursive(&arc_dir, &copy_reord);
    {
        let a_t = RomanArchive::open_existing(&copy_reord).unwrap();
        let r1_before = verify_archive_with_replay(&a_t, 1).unwrap();
        let mut mt = a_t.load_manifest().unwrap();
        mt.epochs.reverse();
        a_t.save_manifest(&mut mt).unwrap();
        let r1_after = verify_archive_with_replay(&a_t, 1).unwrap();
        assert_eq!(
            r1_before.replays[0].obs_id, r1_after.replays[0].obs_id,
            "Reordering manifest.epochs MUST NOT steer --replay 1 challenge selection"
        );
    }

    // Adversarial V4 Attack 10 (Astra P1 #6): Subtle +1% / +0.05 perturbation across all 81 stamp pixels!
    let copy_subtle = root.join("tamper_subtle_stamp");
    copy_dir_recursive(&arc_dir, &copy_subtle);
    {
        let a_t = RomanArchive::open_existing(&copy_subtle).unwrap();
        let mut mt = a_t.load_manifest().unwrap();
        let ep5 = &mut mt.epochs[5];
        let mut rctd = a_t
            .load_epoch_transients(ep5.transient_file.as_deref().unwrap())
            .unwrap();
        for px in &mut rctd.detections[0].stamp_9x9 {
            if px.abs() > 1.0 {
                *px += 0.01 * px.abs();
            } else {
                *px += 0.05;
            }
        }
        let (tf, tsha) = a_t.save_epoch_transients(&ep5.obs_id, &rctd).unwrap();
        ep5.transient_file = Some(tf);
        ep5.transient_sha256 = Some(tsha);
        a_t.save_manifest(&mut mt).unwrap();
        let r = verify_archive_with_replay(&a_t, 6).unwrap();
        assert!(
            !r.replay_passed,
            "Subtle +1%/+0.05 stamp perturbation MUST fail strict binary16 V4 replay"
        );
    }

    // Adversarial V4 Attack 11 (Astra P1 #7): Flipping transient_ref_frames on an empty epoch (1 <-> 5)!
    let copy_empty_rf = root.join("tamper_empty_rf");
    copy_dir_recursive(&arc_dir, &copy_empty_rf);
    {
        let a_t = RomanArchive::open_existing(&copy_empty_rf).unwrap();
        let mut mt = a_t.load_manifest().unwrap();
        assert_eq!(mt.epochs[1].transient_count, Some(0));
        assert_eq!(mt.epochs[1].transient_ref_frames, Some(1));
        mt.epochs[1].transient_ref_frames = Some(5);
        a_t.save_manifest(&mut mt).unwrap();
        let v = a_t.validate().unwrap();
        assert!(
            !v.valid,
            "Flipping transient_ref_frames 1 -> 5 on empty bootstrap epoch MUST fail provenance validation"
        );
    }

    // Adversarial V4 Attack 12 (Astra P1 #8): Sub-rounding perturbations MUST change snapshot_digest!
    {
        let orig_dig = m.snapshot_digest.clone();
        let mut m2 = m.clone();
        m2.epochs[0].spacecraft_pos_km.as_mut().unwrap()[0] += 0.0001;
        assert_ne!(
            m2.compute_snapshot_digest(),
            orig_dig,
            "0.0001 km perturbation must change V4 digest"
        );
        let mut m3 = m.clone();
        m3.epochs[0].spacecraft_vel_kms.as_mut().unwrap()[0] += 1e-7;
        assert_ne!(
            m3.compute_snapshot_digest(),
            orig_dig,
            "1e-7 km/s perturbation must change V4 digest"
        );
        let mut m4 = m.clone();
        m4.saturated_cores.as_mut().unwrap()[0].centroid_x += 0.001;
        assert_ne!(
            m4.compute_snapshot_digest(),
            orig_dig,
            "0.001 px core centroid perturbation must change V4 digest"
        );
        let mut m5 = m.clone();
        *m5.epochs[0].median_fwhm_px.as_mut().unwrap() += 1e-6;
        assert_ne!(
            m5.compute_snapshot_digest(),
            orig_dig,
            "1e-6 FWHM perturbation must change V4 digest"
        );
    }

    // Adversarial V4 Attack 13 (Astra P1 #9 + Follow-up YAML hardening):
    // Nested meta.unrelated.meta.ephemeris, comment lines with keys, numeric inline comments,
    // and nested block/flow submaps inside `ephemeris:` MUST NOT contaminate direct values!
    {
        let p_bad_yaml = root.join("nested_meta_ephemeris.asdf");
        let tricky_yaml = "#ASDF 1.0.0\n#ASDF_STANDARD 1.5.0\n%YAML 1.1\n---\nroman: !<tag:stsci.edu:roman/wfi_image-1.0.0>\n  meta:\n    unrelated:\n      meta:\n        ephemeris: {frame: BAD, type: BAD, time: BAD, spatial_x: 99, velocity_z: 42}\n    ephemeris:\n      # frame: COMMENT_BAD spatial_x: 999\n      other_field: ok # type: COMMENT_BAD\n      nested_block:\n        frame: SUBMAP_BAD\n        spatial_x: 777.0\n      nested_flow: {frame: FLOW_BAD, type: FLOW_BAD, spatial_x: 888.0}\n      ephemeris_reference_frame: ICRS # inline comment\n      time: '2026-10-01T00:00:30Z'\n      type: DEFINITIVE # comment\n      spatial_x: 1500117.8810493585 # km\n      spatial_y: 2.0 # km\n      spatial_z: 3.0\n      velocity_x: 4.0 # km/s\n      velocity_y: 5.0\n      velocity_z: 6.0\n...\n";
        let mut bytes = tricky_yaml.as_bytes().to_vec();
        bytes.extend_from_slice(&[0xD3, b'B', b'L', b'K']);
        bytes.extend_from_slice(&48u16.to_be_bytes());
        bytes.extend_from_slice(&[0u8; 48]);
        fs::write(&p_bad_yaml, bytes).unwrap();
        let meta = inspect_asdf(&p_bad_yaml).unwrap();
        assert_eq!(meta.ephemeris_reference_frame.as_deref(), Some("ICRS"));
        assert_eq!(meta.ephemeris_type.as_deref(), Some("DEFINITIVE"));
        assert_eq!(meta.ephemeris_time.as_deref(), Some("2026-10-01T00:00:30Z"));
        assert_eq!(
            meta.spacecraft_xyz_km,
            Some([1_500_117.8810493585, 2.0, 3.0])
        );
        assert_eq!(meta.spacecraft_vxyz_kms, Some([4.0, 5.0, 6.0]));

        // Multiline nested flow mapping inside `ephemeris:` (Astra P1 #5 regression):
        let p_ml_flow = root.join("multiline_nested_flow_ephemeris.asdf");
        let ml_flow_yaml = "#ASDF 1.0.0\n#ASDF_STANDARD 1.5.0\n%YAML 1.1\n---\nroman: !<tag:stsci.edu:roman/wfi_image-1.0.0>\n  meta:\n    ephemeris: {other: {frame: WRONG, spatial_x: 900},\n      frame: ICRS, type: DEFINITIVE,\n      time: '2026-10-01T00:00:30Z',\n      nested_ml: {\n        frame: WRONG2,\n        velocity_x: 999\n      },\n      spatial_x: 1500117.8810493585, spatial_y: 2, spatial_z: 3,\n      velocity_x: 4, velocity_y: 5, velocity_z: 6}\n...\n";
        let mut bytes2 = ml_flow_yaml.as_bytes().to_vec();
        bytes2.extend_from_slice(&[0xD3, b'B', b'L', b'K']);
        bytes2.extend_from_slice(&48u16.to_be_bytes());
        bytes2.extend_from_slice(&[0u8; 48]);
        fs::write(&p_ml_flow, bytes2).unwrap();
        let meta2 = inspect_asdf(&p_ml_flow).unwrap();
        assert_eq!(meta2.ephemeris_reference_frame.as_deref(), Some("ICRS"));
        assert_eq!(meta2.ephemeris_type.as_deref(), Some("DEFINITIVE"));
        assert_eq!(
            meta2.ephemeris_time.as_deref(),
            Some("2026-10-01T00:00:30Z")
        );
        assert_eq!(
            meta2.spacecraft_xyz_km,
            Some([1_500_117.8810493585, 2.0, 3.0])
        );
        assert_eq!(meta2.spacecraft_vxyz_kms, Some([4.0, 5.0, 6.0]));

        // Multiline quoted strings containing `}` braces & mapping-like text inside flow & block
        // mappings (Astra P1 #5 follow-up regressions):
        let p_ml_quote = root.join("multiline_quoted_flow_ephemeris.asdf");
        let ml_quote_yaml = "#ASDF 1.0.0\n#ASDF_STANDARD 1.5.0\n%YAML 1.1\n---\nroman: !<tag:stsci.edu:roman/wfi_image-1.0.0>\n  meta:\n    ephemeris: {other: {note: \"first line\n      } brace\n      frame: WRONG_QUOTED, spatial_x: 901\n      last line\", frame: WRONG, spatial_x: 900},\n      comment_val: \"frame: QUOTED_MAP, type: QUOTED_TYPE, spatial_x: 888\",\n      frame: ICRS, type: DEFINITIVE,\n      time: '2026-10-01T00:00:30Z',\n      spatial_x: 1500117.8810493585, spatial_y: 2, spatial_z: 3,\n      velocity_x: 4, velocity_y: 5, velocity_z: 6}\n...\n";
        let mut bytes3 = ml_quote_yaml.as_bytes().to_vec();
        bytes3.extend_from_slice(&[0xD3, b'B', b'L', b'K']);
        bytes3.extend_from_slice(&48u16.to_be_bytes());
        bytes3.extend_from_slice(&[0u8; 48]);
        fs::write(&p_ml_quote, bytes3).unwrap();
        let meta3 = inspect_asdf(&p_ml_quote).unwrap();
        assert_eq!(meta3.ephemeris_reference_frame.as_deref(), Some("ICRS"));
        assert_eq!(meta3.ephemeris_type.as_deref(), Some("DEFINITIVE"));
        assert_eq!(
            meta3.ephemeris_time.as_deref(),
            Some("2026-10-01T00:00:30Z")
        );
        assert_eq!(
            meta3.spacecraft_xyz_km,
            Some([1_500_117.8810493585, 2.0, 3.0])
        );
        assert_eq!(meta3.spacecraft_vxyz_kms, Some([4.0, 5.0, 6.0]));

        let p_blk_quote = root.join("multiline_quoted_block_ephemeris.asdf");
        let blk_quote_yaml = "#ASDF 1.0.0\n#ASDF_STANDARD 1.5.0\n%YAML 1.1\n---\nroman: !<tag:stsci.edu:roman/wfi_image-1.0.0>\n  meta:\n    ephemeris:\n      note: \"quoted mapping\n      frame: WRONG_BLK\n      spatial_x: 999\"\n      single_note: 'frame: WRONG_SINGLE'\n      frame: ICRS\n      type: DEFINITIVE\n      time: '2026-10-01T00:00:30Z'\n      spatial_x: 1500117.8810493585\n      spatial_y: 2\n      spatial_z: 3\n      velocity_x: 4\n      velocity_y: 5\n      velocity_z: 6\n...\n";
        let mut bytes4 = blk_quote_yaml.as_bytes().to_vec();
        bytes4.extend_from_slice(&[0xD3, b'B', b'L', b'K']);
        bytes4.extend_from_slice(&48u16.to_be_bytes());
        bytes4.extend_from_slice(&[0u8; 48]);
        fs::write(&p_blk_quote, bytes4).unwrap();
        let meta4 = inspect_asdf(&p_blk_quote).unwrap();
        assert_eq!(meta4.ephemeris_reference_frame.as_deref(), Some("ICRS"));
        assert_eq!(meta4.ephemeris_type.as_deref(), Some("DEFINITIVE"));
        assert_eq!(
            meta4.ephemeris_time.as_deref(),
            Some("2026-10-01T00:00:30Z")
        );
        assert_eq!(
            meta4.spacecraft_xyz_km,
            Some([1_500_117.8810493585, 2.0, 3.0])
        );
        assert_eq!(meta4.spacecraft_vxyz_kms, Some([4.0, 5.0, 6.0]));

        // Plain scalars containing apostrophes (both two apostrophes and a single apostrophe!)
        // MUST NOT enter quoted-string mode or swallow subsequent fields/arrays!
        for (name, extra_line) in [
            (
                "plain_two_apostrophes.asdf",
                "      label: telescope's orbit,\n",
            ),
            (
                "plain_one_apostrophe.asdf",
                "      label: telescope orbit,\n",
            ),
        ] {
            let p_ap = root.join(name);
            let ap_yaml = format!(
                "#ASDF 1.0.0\n#ASDF_STANDARD 1.5.0\n%YAML 1.1\n---\nroman: !<tag:stsci.edu:roman/wfi_image-1.0.0>\n  meta:\n    ephemeris: {{note: spacecraft's position,\n      frame: ICRS, type: DEFINITIVE,\n{extra_line}      time: '2026-10-01T00:00:30Z',\n      spatial_x: 1500117.8810493585, spatial_y: 2, spatial_z: 3,\n      velocity_x: 4, velocity_y: 5, velocity_z: 6}}\n  data: !core/ndarray-1.0.0\n    source: 0\n    datatype: float32\n    byteorder: little\n    shape: [8, 8]\n...\n"
            );
            let mut bytes5 = ap_yaml.as_bytes().to_vec();
            bytes5.extend_from_slice(&[0xD3, b'B', b'L', b'K']);
            bytes5.extend_from_slice(&48u16.to_be_bytes());
            bytes5.extend_from_slice(&[0u8; 48]);
            fs::write(&p_ap, bytes5).unwrap();
            let meta5 = inspect_asdf(&p_ap).unwrap();
            assert_eq!(meta5.ephemeris_reference_frame.as_deref(), Some("ICRS"));
            assert_eq!(meta5.ephemeris_type.as_deref(), Some("DEFINITIVE"));
            assert_eq!(
                meta5.ephemeris_time.as_deref(),
                Some("2026-10-01T00:00:30Z")
            );
            assert_eq!(
                meta5.spacecraft_xyz_km,
                Some([1_500_117.8810493585, 2.0, 3.0])
            );
            assert_eq!(meta5.spacecraft_vxyz_kms, Some([4.0, 5.0, 6.0]));
            assert_eq!(
                meta5.arrays.len(),
                1,
                "Subsequent ndarray metadata must remain intact for {name}"
            );
        }
    }

    // Adversarial V4 Attack 14 (Astra P0 #2): Flipping alignment_accepted true -> false to strip
    // transient detections MUST fail replay!
    let copy_align_flip = root.join("tamper_align_flip");
    copy_dir_recursive(&arc_dir, &copy_align_flip);
    {
        let a_t = RomanArchive::open_existing(&copy_align_flip).unwrap();
        let mut mt = a_t.load_manifest().unwrap();
        let ep5 = &mut mt.epochs[5];
        assert!(ep5.alignment_accepted);
        ep5.alignment_accepted = false;
        ep5.transient_file = None;
        ep5.transient_sha256 = None;
        ep5.transient_count = None;
        ep5.transient_total_detected = None;
        ep5.transient_min_retained_snr = None;
        ep5.transient_ref_frames = None;
        a_t.save_manifest(&mut mt).unwrap();
        let r = verify_archive_with_replay(&a_t, 6).unwrap();
        assert!(
            !r.replay_passed,
            "Flipping alignment_accepted true -> false to omit transient detections MUST fail replay"
        );
    }

    // Adversarial V4 Attack 15 (Astra P1 bootstrap swap): Swapping boot_ids[1] and boot_ids[4]
    // together with their transient_ref_frames (1 <-> 5) MUST fail validation!
    let copy_boot_swap = root.join("tamper_boot_swap");
    copy_dir_recursive(&arc_dir, &copy_boot_swap);
    {
        let a_t = RomanArchive::open_existing(&copy_boot_swap).unwrap();
        let mut mt = a_t.load_manifest().unwrap();
        let b = mt.ref_diff_bootstrap_obs_ids.as_mut().unwrap();
        b.swap(1, 4);
        mt.epochs[1].transient_ref_frames = Some(5);
        mt.epochs[4].transient_ref_frames = Some(1);
        a_t.save_manifest(&mut mt).unwrap();
        let v = a_t.validate().unwrap();
        assert!(
            !v.valid,
            "Swapping refDiffBootstrapObsIds[1] and [4] MUST fail V5 chronological provenance validation"
        );
    }

    // Adversarial V4 Attack 16 (Astra P1 affine & expTimeS commitment + replay):
    let copy_aff_exp = root.join("tamper_affine_exp");
    copy_dir_recursive(&arc_dir, &copy_aff_exp);
    {
        let mut m_aff = m.clone();
        m_aff.epochs[1].affine.a1 = 2.0;
        assert_ne!(
            m_aff.compute_snapshot_digest(),
            m.snapshot_digest,
            "Perturbing affine.a1 MUST change V4 snapshotDigest"
        );
        let mut m_exp = m.clone();
        m_exp.epochs[1].exp_time_s = Some(60.0001);
        assert_ne!(
            m_exp.compute_snapshot_digest(),
            m.snapshot_digest,
            "Perturbing expTimeS by 0.0001s MUST change V4 snapshotDigest"
        );
        let a_t = RomanArchive::open_existing(&copy_aff_exp).unwrap();
        let mut mt = a_t.load_manifest().unwrap();
        mt.epochs[1].affine.a1 = 2.0;
        a_t.save_manifest(&mut mt).unwrap();
        let r = verify_archive_with_replay(&a_t, 6).unwrap();
        assert!(
            !r.replay_passed,
            "Tampered affine.a1 MUST fail strict V4 replay"
        );
    }

    // Adversarial V4 Attack 17 (Astra P1 RCTD1 sky_sigma & p_t telemetry):
    let copy_rctd_tel = root.join("tamper_rctd_tel");
    copy_dir_recursive(&arc_dir, &copy_rctd_tel);
    {
        let a_t = RomanArchive::open_existing(&copy_rctd_tel).unwrap();
        let mut mt = a_t.load_manifest().unwrap();
        let ep5 = &mut mt.epochs[5];
        let mut rctd = a_t
            .load_epoch_transients(ep5.transient_file.as_deref().unwrap())
            .unwrap();
        rctd.sky_sigma *= 4.0;
        rctd.p_t *= 3.0;
        let (tf, tsha) = a_t.save_epoch_transients(&ep5.obs_id, &rctd).unwrap();
        ep5.transient_file = Some(tf);
        ep5.transient_sha256 = Some(tsha);
        a_t.save_manifest(&mut mt).unwrap();
        let r = verify_archive_with_replay(&a_t, 6).unwrap();
        assert!(
            !r.replay_passed,
            "Tampered RCTD1 sky_sigma / p_t MUST fail strict V4 replay"
        );
    }

    // Adversarial V4 Attack 18 (Astra P1 schemaVersion=1 + empty snapshotDigest on V5):
    let copy_s1 = root.join("tamper_v5_schema1");
    copy_dir_recursive(&arc_dir, &copy_s1);
    {
        let mut raw_m: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(copy_s1.join("manifest.json")).unwrap())
                .unwrap();
        raw_m["schemaVersion"] = serde_json::json!(1);
        raw_m["snapshotDigest"] = serde_json::json!("");
        fs::write(
            copy_s1.join("manifest.json"),
            serde_json::to_string_pretty(&raw_m).unwrap(),
        )
        .unwrap();
        let a_t = RomanArchive::open_existing(&copy_s1).unwrap();
        let v = a_t.validate().unwrap();
        assert!(
            !v.valid,
            "V5 manifest declaring schemaVersion=1 with empty snapshotDigest MUST fail validation"
        );
        let r = verify_archive_with_replay(&a_t, 6).unwrap();
        assert!(
            !r.structural_valid && !r.replay_passed,
            "V5 schemaVersion=1 + empty snapshotDigest MUST fail full verification"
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

    // 5. Bonus #1: Empty snapshot_digest on schema_version >= 2 MUST fail validate()!
    {
        let mut raw_m: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(arc_dir.join("manifest.json")).unwrap())
                .unwrap();
        raw_m["snapshotDigest"] = serde_json::Value::String(String::new());
        fs::write(
            arc_dir.join("manifest.json"),
            serde_json::to_string_pretty(&raw_m).unwrap(),
        )
        .unwrap();
        let v_empty = arc.validate().unwrap();
        assert!(
            !v_empty.valid,
            "Empty snapshotDigest on schema_version >= 2 MUST fail validate()"
        );
    }

    // 6. Bonus #2: V5-only inventory MUST advertise PROFILE_VERSION_V5 & matching digest!
    {
        let contrib_root = root.join("v5_only_contribs");
        let shard_dst = contrib_root.join("gbtds_f1_wfi01").join("alice");
        copy_dir_recursive(&export_dir, &shard_dst);
        let shard_arc = RomanArchive::open_existing(&shard_dst).unwrap();
        let sm = shard_arc.load_manifest().unwrap();
        let receipt = VerificationReceipt {
            schema_version: 1,
            sector_id: "gbtds_f1_wfi01".into(),
            contributor: "alice".into(),
            first_verified_at: None,
            verified_at: "2026-10-01T12:00:00Z".into(),
            trust_tier: "ci_replay_verified".into(),
            snapshot_digest: sm.snapshot_digest.clone(),
            profile_digest: sm.profile_digest.clone(),
            catalog_digest: sm.catalog_digest.clone(),
            epochs_replayed: sm.epochs.len(),
            all_exact_payload_match: true,
            replay_passed: true,
        };
        fs::write(
            shard_dst.join("verification.json"),
            serde_json::to_string_pretty(&receipt).unwrap(),
        )
        .unwrap();
        let inv_out = root.join("v5_only_inventory.json");
        let inv = build_community_inventory(&[shard_dst], &inv_out).unwrap();
        assert_eq!(
            inv.profile_version, PROFILE_VERSION_V5,
            "V5-only inventory must advertise roman-l2-v5-mjy-rce3"
        );
        assert_eq!(inv.profile_digest, sm.profile_digest);
    }

    // 7. Astra P1 #10: Saturated-core halo masking MUST filter intermediate mover detections too!
    {
        let mov_dir = root.join("mover_halo_arc");
        let mov_arc = RomanArchive::open_or_create(&mov_dir).unwrap();
        let cat_dig = mov_arc.save_catalog(&cat).unwrap();
        let mut mov_m = ArchiveManifest {
            schema_version: ARCHIVE_SCHEMA_VERSION,
            extractor_version: "test".into(),
            extraction_profile: profile.clone(),
            profile_digest: profile.digest(),
            catalog_digest: cat_dig,
            snapshot_digest: String::new(),
            master_obs_id: "r0105402002001002000_0001_wfi01_f146_cal".into(),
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
                centroid_x: 600.0,
                centroid_y: 500.0,
                r_eq_px: 20.0,
                area_px: 1256,
                bbox: [580, 480, 620, 520],
                cause: "saturated".into(),
                edge_touch: false,
            }]),
            raw_bytes_ingested_total: 8000,
            archive_bytes_total: 0,
            compression_ratio: 0.0,
            epochs: Vec::new(),
        };
        let mut mpref = [0u8; 16];
        mpref.copy_from_slice(&mov_m.catalog_digest.as_bytes()[..16]);
        // 8-frame synthetic asteroid moving linearly from x=480 to x=690 at y=500 (30 px/hr).
        // Frame 4 lands directly on the saturated core at x=600, y=500 (dist=0 <= 1.15*20+4=27 px)!
        for ei in 0..8usize {
            let obs_id = format!("r0105402002001002{:03}_0001_wfi01_f146_cal", ei);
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
            let (ef, psha, asha) = mov_arc.save_epoch_records(&obs_id, &recs).unwrap();
            let mid_iso = format!("2026-10-01T0{ei}:00:30Z");
            let mjd_mid = roman_star_analyzer::cutout::parse_iso_seconds(&mid_iso).unwrap()
                / 86400.0
                + 40587.0;
            let x_pos = 480.0 + ei as f32 * 30.0;
            let y_pos = 500.0f32;
            let rctd = Rctd1Epoch {
                mjd_mid,
                sky_sigma: 1.0,
                p_t: 1.0,
                catalog_digest_prefix: mpref,
                detections: vec![Rctd1Detection {
                    x_ref: x_pos,
                    y_ref: y_pos,
                    ra_deg: 266.4 + (x_pos as f64 - 500.0) * 0.11 / 3600.0,
                    dec_deg: -29.0,
                    flux: 300.0,
                    snr: 22.0,
                    ref_flux: 0.0,
                    peak_conc: 0.3,
                    roundness: 0.0,
                    neg_dipole_ratio: 0.04,
                    nearest_star_sep_px: 30.0,
                    flags: TRANSIENT_FLAG_BLANK_SKY | TRANSIENT_FLAG_HAS_WCS,
                    stamp_9x9: stamp.clone(),
                }],
            };
            let (tf, tsha) = mov_arc.save_epoch_transients(&obs_id, &rctd).unwrap();
            mov_m.epochs.push(ArchiveEpochEntry {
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
                input_sha256: format!("{:064x}", ei + 100),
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
                transient_total_detected: Some(1),
                transient_min_retained_snr: Some(22.0),
                transient_ref_frames: Some(if ei < 4 { 1 } else { 5 }),
            });
        }
        mov_m.ref_diff_bootstrap_obs_ids = Some(
            mov_m.epochs[0..5]
                .iter()
                .map(|e| e.obs_id.clone())
                .collect(),
        );
        mov_arc.save_manifest(&mut mov_m).unwrap();
        let (mov_rep, _) = link_movers_from_archive(&mov_arc, 4, 2.0, 200.0, false).unwrap();
        assert_eq!(
            mov_rep.tracks.len(),
            1,
            "8-frame asteroid passing across a saturated core must still link from clean frames"
        );
        assert_eq!(
            mov_rep.tracks[0].matched_frames, 7,
            "Intermediate frame 4 inside saturated core halo (600,500) MUST be excluded (7/8 clean frames)"
        );
        assert!(
            mov_rep.tracks[0]
                .points
                .iter()
                .all(|d| (d.x - 600.0).hypot(d.y - 500.0) > 27.0),
            "No linked mover detection may lie inside the saturated core halo"
        );
    }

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
