use roman_star_analyzer::archive::{
    ArchiveEpochEntry, ArchiveManifest, ArchiveStar, ExtractionProfile, RawStarEpoch, RomanArchive,
    ARCHIVE_SCHEMA_VERSION, CANONICAL_MAX_STARS,
};
use roman_star_analyzer::cutout::{measure_stamp_morphology, parse_iso_seconds};
use roman_star_analyzer::timeseries::{ingest_l2_series, Affine2D, IngestConfig};
use roman_star_analyzer::transients::{
    assess_mover_orbit_readiness, link_movers_from_archive, link_visits_cross_match, ForcedSpool,
    NewSourceSearchReport, Rctd1Detection, Rctd1Epoch, TRANSIENT_FLAG_BLANK_SKY,
    TRANSIENT_FLAG_HAS_WCS,
};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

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
        "#ASDF 1.0.0\n#ASDF_STANDARD 1.5.0\n%YAML 1.1\n%TAG ! tag:stsci.edu:asdf/\n---\nroman: !<tag:stsci.edu:roman/wfi_image-1.0.0>\n  meta:\n    exposure:\n      start_time: '{start_iso}'\n      mid_time: '{mid_iso}'\n      end_time: '{end_iso}'\n    instrument:\n      detector: WFI01\n      optical_element: F146\n    pointing:\n      ra_v1: 266.4000\n      dec_v1: -29.0000\n    photometry:\n      conversion_megajanskys: 1.0\n      pixel_area: 2.84e-13\n    ephemeris:\n      ephemeris_reference_frame: ICRS\n      time: '{mid_iso}'\n      type: DEFINITIVE\n      spatial_x: {:.6}\n      spatial_y: {:.6}\n      spatial_z: {:.6}\n      velocity_x: {:.6}\n      velocity_y: {:.6}\n      velocity_z: {:.6}\n    wcs: !transform/fitswcs_imaging-1.0.0\n      crpix: [128.0, 128.0]\n      crval: [266.4, -29.0]\n      cdelt: [-0.0000305556, 0.0000305556]\n      pc: [[1.0, 0.0], [0.0, 1.0]]\n  data: !core/ndarray-1.0.0\n    source: 0\n    datatype: float32\n    byteorder: little\n    shape: [{h}, {w}]\n  err: !core/ndarray-1.0.0\n    source: 1\n    datatype: float32\n    byteorder: little\n    shape: [{h}, {w}]\n  dq: !core/ndarray-1.0.0\n    source: 2\n    datatype: uint32\n    byteorder: little\n    shape: [{h}, {w}]\n...\n",
        pos_km[0], pos_km[1], pos_km[2], vel_kms[0], vel_kms[1], vel_kms[2]
    );

    let mut buf = yaml.into_bytes();
    let write_block = |buf: &mut Vec<u8>, payload: &[u8]| {
        buf.extend_from_slice(&[0xD3, b'B', b'L', b'K']);
        let header_size: u16 = 48;
        buf.extend_from_slice(&header_size.to_be_bytes());
        buf.extend_from_slice(&0u32.to_be_bytes());
        buf.extend_from_slice(&[0u8; 4]);
        let len = payload.len() as u64;
        buf.extend_from_slice(&len.to_be_bytes());
        buf.extend_from_slice(&len.to_be_bytes());
        buf.extend_from_slice(&len.to_be_bytes());
        buf.extend_from_slice(&[0u8; 16]);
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

fn add_gaussian(img: &mut [f32], w: usize, h: usize, cx: f64, cy: f64, amp: f64, sigma: f64) {
    let r = (sigma * 5.0).ceil() as i32;
    let x0 = (cx.floor() as i32 - r).max(0) as usize;
    let x1 = (cx.ceil() as i32 + r).min(w as i32 - 1) as usize;
    let y0 = (cy.floor() as i32 - r).max(0) as usize;
    let y1 = (cy.ceil() as i32 + r).min(h as i32 - 1) as usize;
    let inv2s2 = 1.0 / (2.0 * sigma * sigma);
    for y in y0..=y1 {
        let dy = y as f64 - cy;
        for x in x0..=x1 {
            let dx = x as f64 - cx;
            img[y * w + x] += (amp * (-(dx * dx + dy * dy) * inv2s2).exp()) as f32;
        }
    }
}

fn make_temp_dir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "roman_phase3_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

#[test]
fn phase3_forced_new_sources_raii_spool_and_digest_invariance() {
    let root = make_temp_dir("forced_spool");
    let w = 256usize;
    let h = 256usize;

    let mut stars = Vec::new();
    for gy in 0..6 {
        for gx in 0..6 {
            let sx = 24.0 + gx as f64 * 40.0 + ((gy * 7) % 5) as f64;
            let sy = 24.0 + gy as f64 * 40.0 + ((gx * 5) % 5) as f64;
            stars.push((sx, sy, 2200.0 + ((gx + gy) % 4) as f64 * 400.0));
        }
    }

    let mut asdf_paths = Vec::new();
    for ei in 0..6usize {
        let mut data = vec![10.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let n = (((x * 37 + y * 91 + ei * 17) % 19) as f32 - 9.0) * 0.08;
                data[y * w + x] += n;
            }
        }
        let dq = vec![0u32; w * h];
        let dither_x = ei as f64 * 1.1;
        let dither_y = -(ei as f64 * 0.8);
        for &(sx, sy, amp) in &stars {
            add_gaussian(&mut data, w, h, sx + dither_x, sy + dither_y, amp, 0.9);
        }
        // Blank-sky supernova erupts ONLY on epochs 3, 4, 5 (absent on epochs 0, 1, 2!)
        if ei >= 3 {
            add_gaussian(
                &mut data,
                w,
                h,
                145.0 + dither_x,
                152.0 + dither_y,
                850.0,
                0.9,
            );
        }
        let start_iso = format!("2026-10-02T0{ei}:00:00Z");
        let mid_iso = format!("2026-10-02T0{ei}:00:30Z");
        let end_iso = format!("2026-10-02T0{ei}:01:00Z");
        let p = root.join(format!(
            "r0105402002001003{:03}_0001_wfi01_f146_cal.asdf",
            ei + 1
        ));
        write_synthetic_l2_asdf(
            &p,
            w,
            h,
            &data,
            &dq,
            &start_iso,
            &mid_iso,
            &end_iso,
            [1_500_000.0, -240_000.0, 85_000.0],
            [0.25, -0.18, 0.04],
        );
        asdf_paths.push(p.to_string_lossy().to_string());
    }

    // Ingest once WITHOUT forced_new_sources and once WITH forced_new_sources:
    let arc_plain = root.join("arc_plain");
    let arc_forced = root.join("arc_forced");
    let cfg_plain = IngestConfig {
        max_stars: CANONICAL_MAX_STARS,
        forced_new_sources: false,
        run_analysis: true,
        ..Default::default()
    };
    let cfg_forced = IngestConfig {
        max_stars: CANONICAL_MAX_STARS,
        forced_new_sources: true,
        run_analysis: true,
        ..Default::default()
    };
    ingest_l2_series(&asdf_paths, &arc_plain, &cfg_plain).unwrap();
    ingest_l2_series(&asdf_paths, &arc_forced, &cfg_forced).unwrap();

    // 1. Cryptographic invariance: --forced-new-sources MUST NOT alter snapshotDigest, profileDigest,
    //    catalogDigest, or any RCTD1 artifact SHA-256!
    let m_plain = RomanArchive::open_existing(&arc_plain)
        .unwrap()
        .load_manifest()
        .unwrap();
    let m_forced = RomanArchive::open_existing(&arc_forced)
        .unwrap()
        .load_manifest()
        .unwrap();
    assert_eq!(m_plain.snapshot_digest, m_forced.snapshot_digest);
    assert_eq!(m_plain.profile_digest, m_forced.profile_digest);
    assert_eq!(m_plain.catalog_digest, m_forced.catalog_digest);

    // 2. RAII scratch cleanup: NO temporary `.tmp_ingest_*` or `forced_spool` dirs left behind!
    for entry in fs::read_dir(&arc_forced).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().to_string();
        assert!(
            !name.starts_with(".tmp_ingest") && !name.contains("forced_spool"),
            "RAII guard must delete all temporary forced-spool directories (found {name})"
        );
    }

    // Also explicitly verify ForcedSpool Drop cleanup on drop!
    let drop_dir = root.join("explicit_drop_spool");
    {
        let mut sp = ForcedSpool::new(drop_dir.clone()).unwrap();
        sp.write_epoch(
            "ep0",
            64,
            64,
            &vec![0.0f32; 4096],
            &vec![1.0f32; 4096],
            &vec![1u8; 4096],
        )
        .unwrap();
        assert!(drop_dir.exists());
    }
    assert!(
        !drop_dir.exists(),
        "ForcedSpool::drop must delete scratch directory immediately"
    );

    // 3. Forced light curve covers ALL 6 epochs (including pre-explosion epochs 0, 1, 2!)
    let ns_plain: NewSourceSearchReport =
        serde_json::from_slice(&fs::read(arc_plain.join("analysis/new_sources.json")).unwrap())
            .unwrap();
    assert_eq!(ns_plain.transients.len(), 1);
    assert!(ns_plain.transients[0].forced_light_curve.is_empty());

    let ns_forced: NewSourceSearchReport =
        serde_json::from_slice(&fs::read(arc_forced.join("analysis/new_sources.json")).unwrap())
            .unwrap();
    assert_eq!(ns_forced.transients.len(), 1);
    let tr = &ns_forced.transients[0];
    assert_eq!(
        tr.forced_light_curve.len(),
        6,
        "Forced light curve must measure ALL 6 spooled epochs including pre-explosion non-detections"
    );
    // Pre-explosion epochs (0, 1, 2): valid, non-detection, positive 3-sigma upper limit!
    for ep in &tr.forced_light_curve[0..3] {
        assert!(ep.valid);
        assert!(
            !ep.detected && ep.snr < 3.0,
            "Pre-explosion epoch {} should be non-detection (got snr={})",
            ep.obs_id,
            ep.snr
        );
        assert!(ep.upper_limit_3sig > 0.0);
        assert_eq!(ep.photometry_source, "local_advisory_forced_r25");
    }
    // Post-explosion epochs (3, 4, 5): valid, high-SNR forced detection!
    for ep in &tr.forced_light_curve[3..6] {
        assert!(ep.valid);
        assert!(
            ep.detected && ep.snr > 10.0 && ep.flux_r25 > 1000.0,
            "Post-explosion epoch {} must be strongly detected (got flux={}, snr={})",
            ep.obs_id,
            ep.flux_r25,
            ep.snr
        );
    }
    // Offline stamp morphology must also be populated and circular (not trailed) for a point-source SN!
    let morph = tr
        .morphology
        .as_ref()
        .expect("NewSourceTransient must include offline 2nd-moment stamp morphology");
    assert!(
        morph.axis_ratio < 1.35,
        "Round SN stamp axis_ratio={}",
        morph.axis_ratio
    );
    assert!(!morph.trailed);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn phase3_offline_stamp_morphology_round_vs_trailed() {
    // 1. Circular Gaussian PSF (sigma = 0.9 px -> FWHM ~ 2.12 px, axis_ratio ~ 1.0) + sky pedestal
    let mut round_stamp = vec![12.5f32; 81];
    for r in 0..9 {
        for c in 0..9 {
            let dx = c as f64 - 4.0;
            let dy = r as f64 - 4.0;
            round_stamp[r * 9 + c] +=
                (200.0 * (-(dx * dx + dy * dy) / (2.0 * 0.9 * 0.9)).exp()) as f32;
        }
    }
    let m_round = measure_stamp_morphology(&round_stamp).unwrap();
    assert!(
        (m_round.axis_ratio - 1.0).abs() < 0.15,
        "Circular PSF should have axis_ratio ~ 1.0, got {}",
        m_round.axis_ratio
    );
    assert!(!m_round.trailed);
    assert!(
        (m_round.fwhm_major_px - 2.12).abs() < 0.45,
        "Expected FWHM ~ 2.1 px, got {}",
        m_round.fwhm_major_px
    );

    // 2. Elongated fast-mover trail tilted at 35 degrees CCW from +X (sigma_major=2.2, sigma_minor=0.7)
    let angle_rad = 35.0_f64.to_radians();
    let (ca, sa) = (angle_rad.cos(), angle_rad.sin());
    let mut trail_stamp = vec![5.0f32; 81];
    for r in 0..9 {
        for c in 0..9 {
            let dx = c as f64 - 4.0;
            let dy = r as f64 - 4.0;
            let u = dx * ca + dy * sa;
            let v = -dx * sa + dy * ca;
            let val = 250.0 * (-(u * u) / (2.0 * 2.2 * 2.2) - (v * v) / (2.0 * 0.7 * 0.7)).exp();
            trail_stamp[r * 9 + c] += val as f32;
        }
    }
    let m_trail = measure_stamp_morphology(&trail_stamp).unwrap();
    assert!(
        m_trail.trailed && m_trail.axis_ratio >= 2.0,
        "Elongated trail must be flagged trailed with axis_ratio >= 2.0, got {:?}",
        m_trail
    );
    assert!(
        (m_trail.trail_angle_deg - 35.0).abs() < 5.0,
        "Trail orientation must recover ~35 deg, got {} deg",
        m_trail.trail_angle_deg
    );
}

#[test]
fn phase3_nvisit_multiband_ra_wrap_rotated_footprint_and_sensitivity() {
    let root = make_temp_dir("multivisit_rawrap");
    let v1_dir = root.join("visit1_f146");
    let v2_dir = root.join("visit2_f146");
    let v3_dir = root.join("visit3_f213");

    // Place field directly straddling the RA = 360°/0° meridian (`RA in [359.98°, 0.02°]`)
    // AND rotate Visit 1 by 25° roll relative to sky axes!
    let roll_rad = 25.0_f64.to_radians();
    let (cr, sr) = (roll_rad.cos(), roll_rad.sin());
    let dec0 = -20.0_f64;
    let cos_dec = dec0.to_radians().cos();
    let px_deg = 0.11 / 3600.0;

    let make_star =
        |id: usize, u_px: f64, v_px: f64, flux: f32, snr: f32, roll: bool| -> ArchiveStar {
            let (xr, yr) = if roll {
                (
                    2044.0 + u_px * cr - v_px * sr,
                    2044.0 + u_px * sr + v_px * cr,
                )
            } else {
                (2044.0 + u_px, 2044.0 + v_px)
            };
            let ra = (u_px * px_deg / cos_dec).rem_euclid(360.0);
            let dec = dec0 + v_px * px_deg;
            ArchiveStar {
                id,
                x_ref: xr,
                y_ref: yr,
                ra_deg: Some(ra),
                dec_deg: Some(dec),
                ref_flux_r15: flux * 0.8,
                ref_flux_r25: flux,
                ref_flux_r35: flux * 1.1,
                ref_snr: snr,
                fwhm_px: 1.9,
                sharpness: 0.45,
                roundness: 0.03,
                psf_chi2: 1.0,
                is_extended: false,
            }
        };

    let mut base_stars = Vec::new();
    let mut id_counter = 0usize;
    for iy in -3..=3 {
        for ix in -3..=3 {
            let u_px = ix as f64 * 450.0;
            let v_px = iy as f64 * 450.0;
            base_stars.push((id_counter, u_px, v_px));
            id_counter += 1;
        }
    }

    // Visit 1 (F146, Day 1, rolled 25°, shallow-ish 8-sigma limit ~ 160 flux: 1000/50*8=160)
    let cat1: Vec<ArchiveStar> = base_stars
        .iter()
        .map(|&(id, u, v)| make_star(id, u, v, 1000.0, 50.0, true))
        .collect();
    // Visit 2 (F146, Day 12, ZP ratio 1.25 -> quiet stars at flux 800, plus:
    //   - True bright SN straddling RA ~ 359.9997° (u=-10 px, v=+20 px) at flux 1800, SNR 40 -> MUST BE FOUND!
    //   - Faint steady star below Visit 1's 8-sigma limit (flux 90, SNR 12) -> MUST BE SUPPRESSED by sensitivity!
    //   - Star outside Visit 1's rotated detector footprint (u=2500, v=2500) -> MUST BE SUPPRESSED by footprint!)
    let mut cat2: Vec<ArchiveStar> = base_stars
        .iter()
        .map(|&(id, u, v)| make_star(id, u, v, 800.0, 50.0, false))
        .collect();
    cat2.push(make_star(100, -10.0, 20.0, 1800.0, 40.0, false));
    cat2.push(make_star(101, 200.0, -150.0, 90.0, 12.0, false));
    cat2.push(make_star(102, 2500.0, 2500.0, 3000.0, 80.0, false));

    // Visit 3 (F213, Day 20, same SN detected in red band F213 at flux 1400, SNR 32!)
    let mut cat3: Vec<ArchiveStar> = base_stars
        .iter()
        .map(|&(id, u, v)| make_star(id, u, v, 900.0, 50.0, false))
        .collect();
    cat3.push(make_star(200, -10.0, 20.0, 1400.0, 32.0, false));

    let write_visit = |dir: &Path, filter: &str, time_iso: &str, stars: &[ArchiveStar]| {
        let arc = RomanArchive::open_or_create(dir).unwrap();
        let cat_d = arc.save_catalog(stars).unwrap();
        let prof = ExtractionProfile::default();
        let obs_id = format!("obs_{filter}_{}", &time_iso[8..10]);
        let recs: Vec<RawStarEpoch> = stars.iter().map(|_| RawStarEpoch::default()).collect();
        let (ef, psha, asha) = arc.save_epoch_records(&obs_id, &recs).unwrap();
        let mut m = ArchiveManifest {
            schema_version: ARCHIVE_SCHEMA_VERSION,
            extractor_version: "test".into(),
            profile_digest: prof.digest(),
            extraction_profile: prof,
            catalog_digest: cat_d,
            snapshot_digest: String::new(),
            filter: Some(filter.into()),
            detector: Some("WFI01".into()),
            ra_v1: Some(0.0),
            dec_v1: Some(dec0),
            pixel_area_sr: 2.84e-13,
            pixel_scale_arcsec: 0.11,
            stamp_size: 15,
            master_obs_id: obs_id.clone(),
            master_stars_count: stars.len(),
            total_detected_ref_stars: stars.len(),
            stamps_archived: false,
            transients_archived: false,
            ref_frame_digest: None,
            master_dia_digest: None,
            ref_diff_bootstrap_obs_ids: None,
            saturated_cores: None,
            raw_bytes_ingested_total: 1000,
            archive_bytes_total: 0,
            compression_ratio: 0.0,
            epochs: vec![ArchiveEpochEntry {
                obs_id: obs_id.clone(),
                source_uri: format!(
                    "https://stpubdata.s3.amazonaws.com/roman/public/1018/L2/{obs_id}.asdf"
                ),
                start_time: time_iso.into(),
                mid_time: Some(time_iso.into()),
                exp_time_s: Some(60.0),
                hours_since_start: 0.0,
                filter: Some(filter.into()),
                detector: Some("WFI01".into()),
                conversion_megajanskys: Some(1.0),
                raw_bytes: 1000,
                input_sha256: "1".repeat(64),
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
            }],
        };
        arc.save_manifest(&mut m).unwrap();
    };

    write_visit(&v1_dir, "F146", "2026-11-01T00:00:00Z", &cat1);
    write_visit(&v2_dir, "F146", "2026-11-12T00:00:00Z", &cat2);
    write_visit(&v3_dir, "F213", "2026-11-20T00:00:00Z", &cat3);

    // Intentionally pass out of chronological order to verify automatic chronological sorting!
    let rep = link_visits_cross_match(&[v3_dir, v1_dir, v2_dir], None).unwrap();
    assert_eq!(rep.visits.len(), 3);
    assert_eq!(rep.visits[0].label, "visit1_f146");
    assert_eq!(rep.visits[1].label, "visit2_f146");
    assert_eq!(rep.visits[2].label, "visit3_f213");
    assert_eq!(
        rep.matched_star_pairs, 49,
        "All 49 steady stars across RA 0/360 seam must match"
    );
    assert!(
        rep.inter_visit_zp_ratio
            .is_some_and(|z| (z - 1.25).abs() < 0.01),
        "Expected F146 ZP ratio Some(1.25), got {:?}",
        rep.inter_visit_zp_ratio
    );
    assert_eq!(rep.band_zeropoints.len(), 1);
    assert_eq!(rep.band_zeropoints[0].filter, "F146");
    assert!(rep.band_zeropoints[0].calibrated);
    assert!(rep.band_zeropoints[0]
        .zp_ratio
        .is_some_and(|z| (z - 1.25).abs() < 0.01));

    // Only the true bright SN near RA 359.9997° must survive (faint star & out-of-footprint star rejected!)
    assert_eq!(
        rep.multi_visit_sources.len(),
        1,
        "Expected exactly 1 deduplicated multi-band SN, got {:?}",
        rep.multi_visit_sources
    );
    let mv = &rep.multi_visit_sources[0];
    assert!(mv.same_filter_validated);
    assert_eq!(
        mv.filters_detected,
        vec!["F146".to_string(), "F213".to_string()]
    );
    assert_eq!(mv.n_visits_detected, 2);
    assert_eq!(mv.n_visits_absent_in_footprint, 1);
    assert_eq!(mv.observations.len(), 3);
    assert!(!mv.observations[0].detected && mv.observations[0].inside_footprint);
    assert!(mv.observations[1].detected && mv.observations[1].filter == "F146");
    assert!(mv.observations[2].detected && mv.observations[2].filter == "F213");
    assert!(mv.observations[1].ab_mag.is_some() && mv.observations[2].ab_mag.is_some());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn phase3_mover_orbit_readiness_and_morphology() {
    let root = make_temp_dir("orbit_readiness");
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
    // Clean round mover stamp
    let mut stamp = vec![0.0f32; 81];
    for r in 0..9 {
        for c in 0..9 {
            let d2 = ((r as f64 - 4.0).powi(2) + (c as f64 - 4.0).powi(2)) / (2.0 * 0.9 * 0.9);
            stamp[r * 9 + c] = (180.0 * (-d2).exp()) as f32;
        }
    }

    let build_mover_archive =
        |name: &str, hours: &[f64], with_ephem: bool, mixed_frame: bool| -> PathBuf {
            let dir = root.join(name);
            let arc = RomanArchive::open_or_create(&dir).unwrap();
            let cat_d = arc.save_catalog(&cat).unwrap();
            let prof = ExtractionProfile::for_options_v5(CANONICAL_MAX_STARS, false);
            let mut m = ArchiveManifest {
                schema_version: ARCHIVE_SCHEMA_VERSION,
                extractor_version: "test".into(),
                extraction_profile: prof.clone(),
                profile_digest: prof.digest(),
                catalog_digest: cat_d,
                snapshot_digest: String::new(),
                master_obs_id: "obs_000".into(),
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
                saturated_cores: Some(Vec::new()),
                raw_bytes_ingested_total: 1000,
                archive_bytes_total: 0,
                compression_ratio: 0.0,
                epochs: Vec::new(),
            };
            let mut pref = [0u8; 16];
            pref.copy_from_slice(&m.catalog_digest.as_bytes()[..16]);
            let base_sec =
                roman_star_analyzer::cutout::parse_iso_seconds("2026-10-05T00:00:00Z").unwrap();
            for (ei, &hr) in hours.iter().enumerate() {
                let obs_id = format!("obs_{ei:03}");
                let recs = vec![RawStarEpoch::default()];
                let (ef, psha, asha) = arc.save_epoch_records(&obs_id, &recs).unwrap();
                let mid_sec = base_sec + hr * 3600.0;
                let mid_iso = roman_star_analyzer::cutout::format_iso_utc_from_seconds(mid_sec);
                let mjd_mid = mid_sec / 86400.0 + 40587.0;
                let x_pos = 500.0 + (hr * 40.0) as f32;
                let y_pos = 700.0 + (hr * 15.0) as f32;
                let rctd = Rctd1Epoch {
                    mjd_mid,
                    sky_sigma: 1.0,
                    p_t: 1.0,
                    catalog_digest_prefix: pref,
                    detections: vec![Rctd1Detection {
                        x_ref: x_pos,
                        y_ref: y_pos,
                        ra_deg: 266.4 + (x_pos as f64 - 500.0) * 0.11 / 3600.0,
                        dec_deg: -29.0 + (y_pos as f64 - 700.0) * 0.11 / 3600.0,
                        flux: 250.0,
                        snr: 20.0,
                        ref_flux: 0.0,
                        peak_conc: 0.3,
                        roundness: 0.0,
                        neg_dipole_ratio: 0.04,
                        nearest_star_sep_px: 30.0,
                        flags: TRANSIENT_FLAG_BLANK_SKY | TRANSIENT_FLAG_HAS_WCS,
                        stamp_9x9: stamp.clone(),
                    }],
                };
                let (tf, tsha) = arc.save_epoch_transients(&obs_id, &rctd).unwrap();
                m.epochs.push(ArchiveEpochEntry {
                    obs_id: obs_id.clone(),
                    source_uri: format!(
                        "https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/{obs_id}.asdf"
                    ),
                    start_time: mid_iso.clone(),
                    mid_time: Some(mid_iso),
                    exp_time_s: Some(60.0),
                    hours_since_start: hr,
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
                    spacecraft_pos_km: if with_ephem {
                        Some([1_500_000.0 + hr * 100.0, -240_000.0, 85_000.0])
                    } else {
                        None
                    },
                    spacecraft_vel_kms: if with_ephem {
                        Some([0.25, -0.18, 0.04])
                    } else {
                        None
                    },
                    ephemeris_reference_frame: if with_ephem {
                        Some(
                            if mixed_frame && ei == 5 {
                                "EME2000"
                            } else {
                                "ICRS"
                            }
                            .into(),
                        )
                    } else {
                        None
                    },
                    ephemeris_time: None,
                    ephemeris_type: if with_ephem {
                        Some("DEFINITIVE".into())
                    } else {
                        None
                    },
                    median_fwhm_px: None,
                    sky_rms: None,
                    transient_total_detected: Some(1),
                    transient_min_retained_snr: Some(20.0),
                    transient_ref_frames: Some(if ei < 4 { 1 } else { 5 }),
                });
            }
            arc.save_manifest(&mut m).unwrap();
            dir
        };

    // Case 1: Short 1.5-hour single tracklet WITH ephemeris -> NOT ready (short arc!)
    let d_short = build_mover_archive("short", &[0.0, 0.3, 0.6, 0.9, 1.2, 1.5], true, false);
    let (r_short, _) = link_movers_from_archive(
        &RomanArchive::open_existing(&d_short).unwrap(),
        5,
        2.0,
        500.0,
        false,
    )
    .unwrap();
    assert_eq!(r_short.tracks.len(), 1);
    let or_short = r_short.tracks[0].orbit_readiness.as_ref().unwrap();
    assert!(!or_short.ready_for_orbit_fit);
    assert!(!or_short.has_multi_tracklet_arc);
    assert!(or_short
        .missing_requirements
        .iter()
        .any(|s| s == "insufficient_arc_or_single_tracklet"));
    assert!(r_short.tracks[0].morphology.is_some());

    // Case 2: 7-hour multi-tracklet arc WITHOUT ephemeris (legacy shard) -> NOT ready!
    let d_no_ephem = build_mover_archive("no_ephem", &[0.0, 0.5, 1.0, 6.0, 6.5, 7.0], false, false);
    let (r_ne, _) = link_movers_from_archive(
        &RomanArchive::open_existing(&d_no_ephem).unwrap(),
        5,
        2.0,
        500.0,
        false,
    )
    .unwrap();
    assert_eq!(r_ne.tracks.len(), 1);
    let or_ne = r_ne.tracks[0].orbit_readiness.as_ref().unwrap();
    assert!(!or_ne.ready_for_orbit_fit);
    assert!(!or_ne.has_observer_state);
    assert!(!or_ne.has_reference_frame);

    // Case 3: 7-hour multi-tracklet arc WITH mixed incompatible reference frames -> NOT ready!
    let d_mixed = build_mover_archive("mixed", &[0.0, 0.5, 1.0, 6.0, 6.5, 7.0], true, true);
    let (r_mx, _) = link_movers_from_archive(
        &RomanArchive::open_existing(&d_mixed).unwrap(),
        5,
        2.0,
        500.0,
        false,
    )
    .unwrap();
    let or_mx = r_mx.tracks[0].orbit_readiness.as_ref().unwrap();
    assert!(!or_mx.ready_for_orbit_fit);
    assert!(or_mx
        .missing_requirements
        .iter()
        .any(|s| s == "inconsistent_ephemeris_reference_frames"));

    // Case 4: 7-hour multi-tracklet arc WITH complete consistent ICRS L2 ephemeris -> READY!
    let d_ready = build_mover_archive("ready", &[0.0, 0.5, 1.0, 6.0, 6.5, 7.0], true, false);
    let (r_ok, _) = link_movers_from_archive(
        &RomanArchive::open_existing(&d_ready).unwrap(),
        5,
        2.0,
        500.0,
        false,
    )
    .unwrap();
    assert_eq!(r_ok.tracks.len(), 1);
    let or_ok = r_ok.tracks[0].orbit_readiness.as_ref().unwrap();
    assert!(
        or_ok.ready_for_orbit_fit,
        "Complete multi-tracklet L2 ephemeris track must be orbit-ready: {:?}",
        or_ok
    );
    assert_eq!(or_ok.tracklet_count, 2);
    assert!(or_ok.missing_requirements.is_empty());
    assert!(or_ok.threat_status_policy.contains("Unassessed"));

    // Regression P0 #1: Duplicate observation IDs (6 points, 5 unique IDs) MUST fail orbit readiness!
    {
        let mut dup_track = r_ok.tracks[0].clone();
        let dup_pt = dup_track.points[2].clone();
        dup_track.points.push(dup_pt);
        dup_track.matched_frames = dup_track.points.len();
        let arc_ok = RomanArchive::open_existing(&d_ready).unwrap();
        let m_ok = arc_ok.load_manifest().unwrap();
        let ep_map: HashMap<&str, &ArchiveEpochEntry> =
            m_ok.epochs.iter().map(|e| (e.obs_id.as_str(), e)).collect();
        let or_dup = assess_mover_orbit_readiness(&dup_track, &ep_map);
        assert!(
            !or_dup.ready_for_orbit_fit,
            "Duplicate obs_ids in track MUST fail orbit readiness"
        );
        assert!(or_dup
            .missing_requirements
            .iter()
            .any(|s| s == "duplicate_observation_ids"));
    }

    // Regression P0 #2: Malformed / invalid calendar / non-finite UTC timestamps MUST fail!
    for bad_ts in [
        "2026-10-05T00:24:00:bogusZ",
        "2026-02-30T12:00:00Z",
        "2026-13-01T00:00:00Z",
        "2026-10-05T25:00:00Z",
        "2026-10-05T00:00:NaNZ",
        "2026-10-05T00:00:00ZZ",
    ] {
        assert!(
            parse_iso_seconds(bad_ts).is_none(),
            "Invalid UTC timestamp '{bad_ts}' MUST be rejected by parse_iso_seconds"
        );
    }
    {
        let arc_ok = RomanArchive::open_existing(&d_ready).unwrap();
        let mut m_bad = arc_ok.load_manifest().unwrap();
        m_bad.epochs[1].mid_time = Some("2026-10-05T00:24:00:bogusZ".into());
        let ep_map: HashMap<&str, &ArchiveEpochEntry> = m_bad
            .epochs
            .iter()
            .map(|e| (e.obs_id.as_str(), e))
            .collect();
        let or_bad_ts = assess_mover_orbit_readiness(&r_ok.tracks[0], &ep_map);
        assert!(
            !or_bad_ts.ready_for_orbit_fit && !or_bad_ts.has_mid_time,
            "Malformed mid_time MUST fail orbit readiness"
        );
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn phase3_astra_gate3_regressions_incremental_forced_zp_filter_dedup_and_labels() {
    let root = make_temp_dir("gate3_regressions");

    // 1. P1 #3: Incremental forced photometry (both 6+1 append AND 3+3 split ingest!)
    let w = 256usize;
    let h = 256usize;
    let mut stars = Vec::new();
    for gy in 0..6 {
        for gx in 0..6 {
            let sx = 24.0 + gx as f64 * 40.0 + ((gy * 7) % 5) as f64;
            let sy = 24.0 + gy as f64 * 40.0 + ((gx * 5) % 5) as f64;
            stars.push((sx, sy, 2200.0 + ((gx + gy) % 4) as f64 * 400.0));
        }
    }
    let mut paths = Vec::new();
    for ei in 0..7usize {
        let mut data = vec![10.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let n = (((x * 37 + y * 91 + ei * 17) % 19) as f32 - 9.0) * 0.08;
                data[y * w + x] += n;
            }
        }
        let dq = vec![0u32; w * h];
        let dx = ei as f64 * 1.1;
        let dy = -(ei as f64 * 0.8);
        for &(sx, sy, amp) in &stars {
            add_gaussian(&mut data, w, h, sx + dx, sy + dy, amp, 0.9);
        }
        if ei >= 3 {
            add_gaussian(&mut data, w, h, 145.0 + dx, 152.0 + dy, 850.0, 0.9);
        }
        let p = root.join(format!(
            "r0105402002001004{:03}_0001_wfi01_f146_cal.asdf",
            ei + 1
        ));
        write_synthetic_l2_asdf(
            &p,
            w,
            h,
            &data,
            &dq,
            &format!("2026-10-03T0{ei}:00:00Z"),
            &format!("2026-10-03T0{ei}:00:30Z"),
            &format!("2026-10-03T0{ei}:01:00Z"),
            [1_500_000.0, -240_000.0, 85_000.0],
            [0.25, -0.18, 0.04],
        );
        paths.push(p.to_string_lossy().to_string());
    }
    let cfg_f = IngestConfig {
        max_stars: CANONICAL_MAX_STARS,
        forced_new_sources: true,
        run_analysis: true,
        ..Default::default()
    };
    // 1a. 6 + 1 incremental append MUST preserve all 7 forced-photometry epochs!
    let arc_61 = root.join("arc_6_plus_1");
    ingest_l2_series(&paths[0..6], &arc_61, &cfg_f).unwrap();
    ingest_l2_series(&paths[6..7], &arc_61, &cfg_f).unwrap();
    let ns_61: NewSourceSearchReport =
        serde_json::from_slice(&fs::read(arc_61.join("analysis/new_sources.json")).unwrap())
            .unwrap();
    assert_eq!(ns_61.transients.len(), 1);
    assert_eq!(
        ns_61.transients[0].forced_light_curve.len(),
        7,
        "6+1 incremental forced ingest must retain all 7 forced photometry points"
    );
    // Verify 6+1 append matches one-shot 7-epoch ingest bit-for-bit on forced fluxes!
    let arc_oneshot = root.join("arc_oneshot_7");
    ingest_l2_series(&paths[0..7], &arc_oneshot, &cfg_f).unwrap();
    let ns_oneshot: NewSourceSearchReport =
        serde_json::from_slice(&fs::read(arc_oneshot.join("analysis/new_sources.json")).unwrap())
            .unwrap();
    for (a, b) in ns_61.transients[0]
        .forced_light_curve
        .iter()
        .zip(ns_oneshot.transients[0].forced_light_curve.iter())
    {
        assert_eq!(a.obs_id, b.obs_id);
        assert!(
            (a.flux_r25 - b.flux_r25).abs() <= 0.01,
            "6+1 forced flux {} must match one-shot 7-epoch flux {} for {}",
            a.flux_r25,
            b.flux_r25,
            a.obs_id
        );
    }

    // 1b. 3 + 3 split ingest (SN has 0 detections in session 1, 3 detections in session 2!)
    //     MUST backfill epochs 0..3 and produce all 6 forced-photometry points!
    let arc_33 = root.join("arc_3_plus_3");
    ingest_l2_series(&paths[0..3], &arc_33, &cfg_f).unwrap();
    ingest_l2_series(&paths[3..6], &arc_33, &cfg_f).unwrap();
    let ns_33: NewSourceSearchReport =
        serde_json::from_slice(&fs::read(arc_33.join("analysis/new_sources.json")).unwrap())
            .unwrap();
    assert_eq!(ns_33.transients.len(), 1);
    assert_eq!(
        ns_33.transients[0].forced_light_curve.len(),
        6,
        "3+3 split forced ingest must backfill earlier epochs to full 6-point forced light curve"
    );
    assert!(ns_33.transients[0].forced_light_curve[0..3]
        .iter()
        .all(|p| p.valid && !p.detected));
    assert!(ns_33.transients[0].forced_light_curve[3..6]
        .iter()
        .all(|p| p.valid && p.detected));

    // 1c. Tampered historical ASDF between split ingests (SHA-256 mismatch!) MUST fail closed!
    {
        let mut tamper_paths = Vec::new();
        for (i, src_p) in paths[0..6].iter().enumerate() {
            let dst = root.join(format!("tamper_ep_{i}.asdf"));
            fs::copy(src_p, &dst).unwrap();
            tamper_paths.push(dst.to_string_lossy().to_string());
        }
        let arc_tamper = root.join("arc_split_tamper");
        ingest_l2_series(&tamper_paths[0..3], &arc_tamper, &cfg_f).unwrap();
        fs::copy(&tamper_paths[5], &tamper_paths[1]).unwrap();
        let err = ingest_l2_series(&tamper_paths[3..6], &arc_tamper, &cfg_f).unwrap_err();
        assert!(
            err.to_string().contains("SHA-256 mismatch"),
            "Swapped historical ASDF during forced backfill must fail closed with SHA-256 mismatch, got: {err}"
        );
        // Retrying while the historical ASDF is STILL swapped MUST continue to fail closed!
        let err_retry = ingest_l2_series(&tamper_paths[3..6], &arc_tamper, &cfg_f).unwrap_err();
        assert!(
            err_retry.to_string().contains("SHA-256 mismatch"),
            "Duplicate-only retry while ASDF remains swapped must STILL fail closed, got: {err_retry}"
        );
        // Restoring the genuine historical ASDF and retrying MUST recover the full 6-epoch forced curve!
        fs::copy(&paths[1], &tamper_paths[1]).unwrap();
        ingest_l2_series(&tamper_paths[3..6], &arc_tamper, &cfg_f).unwrap();
        let ns_rec: NewSourceSearchReport = serde_json::from_slice(
            &fs::read(arc_tamper.join("analysis/new_sources.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            ns_rec.transients[0].forced_light_curve.len(),
            6,
            "Restoring original historical ASDF and retrying must recover complete 6-epoch forced curve"
        );
        assert!(ns_rec.transients[0].forced_light_curve[1].valid);
        assert!(!ns_rec.transients[0].forced_light_curve[1].detected);
    }

    // 1d. Missing historical ASDF between split ingests MUST emit explicit `valid: false` entry!
    {
        let mut miss_paths = Vec::new();
        for (i, src_p) in paths[0..6].iter().enumerate() {
            let dst = root.join(format!("miss_ep_{i}.asdf"));
            fs::copy(src_p, &dst).unwrap();
            miss_paths.push(dst.to_string_lossy().to_string());
        }
        let arc_miss = root.join("arc_split_missing");
        ingest_l2_series(&miss_paths[0..3], &arc_miss, &cfg_f).unwrap();
        fs::remove_file(&miss_paths[1]).unwrap();
        ingest_l2_series(&miss_paths[3..6], &arc_miss, &cfg_f).unwrap();
        let ns_miss: NewSourceSearchReport =
            serde_json::from_slice(&fs::read(arc_miss.join("analysis/new_sources.json")).unwrap())
                .unwrap();
        assert_eq!(ns_miss.transients.len(), 1);
        let lc_m = &ns_miss.transients[0].forced_light_curve;
        assert_eq!(
            lc_m.len(),
            6,
            "Missing historical ASDF must preserve full 6-epoch length with explicit invalid placeholder"
        );
        assert!(
            !lc_m[1].valid && lc_m[1].photometry_source == "local_advisory_forced_r25_unavailable",
            "Missing historical epoch must be explicitly marked valid=false unavailable: {:?}",
            lc_m[1]
        );
    }

    // Helper to build synthetic catalog visits for P1 #1, P1 #2, P1 #4, and label collision tests
    let make_star = |id: usize, u_px: f64, v_px: f64, flux: f32, snr: f32| -> ArchiveStar {
        let px_deg = 0.11 / 3600.0;
        ArchiveStar {
            id,
            x_ref: 2044.0 + u_px,
            y_ref: 2044.0 + v_px,
            ra_deg: Some(150.0 + u_px * px_deg),
            dec_deg: Some(0.0 + v_px * px_deg),
            ref_flux_r15: flux * 0.8,
            ref_flux_r25: flux,
            ref_flux_r35: flux * 1.1,
            ref_snr: snr,
            fwhm_px: 1.9,
            sharpness: 0.45,
            roundness: 0.02,
            psf_chi2: 1.0,
            is_extended: false,
        }
    };
    let write_cat_visit = |dir: &Path,
                           man_filter: Option<&str>,
                           ep_filter: Option<&str>,
                           time_iso: &str,
                           stars: &[ArchiveStar]| {
        let arc = RomanArchive::open_or_create(dir).unwrap();
        let cat_d = arc.save_catalog(stars).unwrap();
        let prof = ExtractionProfile::default();
        let obs_id = format!("obs_{}", &time_iso[8..10]);
        let recs: Vec<RawStarEpoch> = stars.iter().map(|_| RawStarEpoch::default()).collect();
        let (ef, psha, asha) = arc.save_epoch_records(&obs_id, &recs).unwrap();
        let mut m = ArchiveManifest {
            schema_version: ARCHIVE_SCHEMA_VERSION,
            extractor_version: "test".into(),
            profile_digest: prof.digest(),
            extraction_profile: prof,
            catalog_digest: cat_d,
            snapshot_digest: String::new(),
            filter: man_filter.map(str::to_string),
            detector: Some("WFI01".into()),
            ra_v1: Some(150.0),
            dec_v1: Some(0.0),
            pixel_area_sr: 2.84e-13,
            pixel_scale_arcsec: 0.11,
            stamp_size: 15,
            master_obs_id: obs_id.clone(),
            master_stars_count: stars.len(),
            total_detected_ref_stars: stars.len(),
            stamps_archived: false,
            transients_archived: false,
            ref_frame_digest: None,
            master_dia_digest: None,
            ref_diff_bootstrap_obs_ids: None,
            saturated_cores: None,
            raw_bytes_ingested_total: 1000,
            archive_bytes_total: 0,
            compression_ratio: 0.0,
            epochs: vec![ArchiveEpochEntry {
                obs_id: obs_id.clone(),
                source_uri: format!(
                    "https://stpubdata.s3.amazonaws.com/roman/public/1018/L2/{obs_id}.asdf"
                ),
                start_time: time_iso.into(),
                mid_time: Some(time_iso.into()),
                exp_time_s: Some(60.0),
                hours_since_start: 0.0,
                filter: ep_filter.map(str::to_string),
                detector: Some("WFI01".into()),
                conversion_megajanskys: Some(1.0),
                raw_bytes: 1000,
                input_sha256: "2".repeat(64),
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
            }],
        };
        arc.save_manifest(&mut m).unwrap();
    };

    let mut base = Vec::new();
    for iy in -2..=2 {
        for ix in -2..=2 {
            base.push((base.len(), ix as f64 * 500.0, iy as f64 * 500.0));
        }
    }

    // 2. P1 #1: Zeropoint-aware sensitivity validation (both ZP = 0.5 and ZP = 2.0!)
    //    Visit A: steady flux 1000, SNR 50 -> 8-sigma limit = 160.
    let cat_zp_a: Vec<ArchiveStar> = base
        .iter()
        .map(|&(i, u, v)| make_star(i, u, v, 1000.0, 50.0))
        .collect();
    //    Visit B1: steady flux 2000 -> ZP = 0.5. Candidate flux 200 -> in A scale = 100 < 160 -> SUPPRESSED!
    let mut cat_zp_b1: Vec<ArchiveStar> = base
        .iter()
        .map(|&(i, u, v)| make_star(i, u, v, 2000.0, 50.0))
        .collect();
    cat_zp_b1.push(make_star(999, 50.0, 50.0, 200.0, 20.0));
    //    Visit B2: steady flux 500 -> ZP = 2.0. Candidate flux 100 -> in A scale = 200 >= 160 -> VALIDATED!
    let mut cat_zp_b2: Vec<ArchiveStar> = base
        .iter()
        .map(|&(i, u, v)| make_star(i, u, v, 500.0, 50.0))
        .collect();
    cat_zp_b2.push(make_star(998, 50.0, 50.0, 100.0, 20.0));

    let d_zpa = root.join("zp_a");
    let d_zpb1 = root.join("zp_b1");
    let d_zpb2 = root.join("zp_b2");
    write_cat_visit(
        &d_zpa,
        Some("F146"),
        Some("F146"),
        "2026-11-01T00:00:00Z",
        &cat_zp_a,
    );
    write_cat_visit(
        &d_zpb1,
        Some("F146"),
        Some("F146"),
        "2026-11-05T00:00:00Z",
        &cat_zp_b1,
    );
    write_cat_visit(
        &d_zpb2,
        Some("F146"),
        Some("F146"),
        "2026-11-05T00:00:00Z",
        &cat_zp_b2,
    );

    let rep_zp05 = link_visits_cross_match(&[d_zpa.clone(), d_zpb1], None).unwrap();
    assert!(
        rep_zp05.cross_visit_new_sources.is_empty(),
        "ZP=0.5 candidate with normalized flux 100 < 160 MUST be suppressed, got {:?}",
        rep_zp05.cross_visit_new_sources
    );
    let rep_zp20 = link_visits_cross_match(&[d_zpa.clone(), d_zpb2], None).unwrap();
    assert_eq!(
        rep_zp20.cross_visit_new_sources.len(),
        1,
        "ZP=2.0 candidate with normalized flux 200 >= 160 MUST be recovered and validated"
    );
    assert!(rep_zp20.cross_visit_new_sources[0].sensitivity_validated);
    assert_eq!(rep_zp20.inter_visit_zp_ratio, Some(2.0));
    assert_eq!(rep_zp20.inter_visit_zp_err, Some(0.0));
    assert_eq!(rep_zp20.band_zeropoints.len(), 1);
    assert!(rep_zp20.band_zeropoints[0].calibrated);
    assert_eq!(rep_zp20.band_zeropoints[0].calibration_stars, 25);
    assert_eq!(rep_zp20.band_zeropoints[0].zp_ratio_err, Some(0.0));

    // 2a-ii. Phase 2 (`det-v10`): 24 matched high-SNR stars (< 25 minimum gate) MUST fail closed!
    let cat_24_a: Vec<ArchiveStar> = base[..24]
        .iter()
        .map(|&(i, u, v)| make_star(i, u, v, 1000.0, 50.0))
        .collect();
    let mut cat_24_b: Vec<ArchiveStar> = base[..24]
        .iter()
        .map(|&(i, u, v)| make_star(i, u, v, 500.0, 50.0))
        .collect();
    cat_24_b.push(make_star(995, 50.0, 50.0, 100.0, 20.0));
    let d_24a = root.join("zp_24_a");
    let d_24b = root.join("zp_24_b");
    write_cat_visit(
        &d_24a,
        Some("F146"),
        Some("F146"),
        "2026-11-01T00:00:00Z",
        &cat_24_a,
    );
    write_cat_visit(
        &d_24b,
        Some("F146"),
        Some("F146"),
        "2026-11-05T00:00:00Z",
        &cat_24_b,
    );
    let rep_24 = link_visits_cross_match(&[d_24a, d_24b], None).unwrap();
    assert_eq!(rep_24.inter_visit_zp_ratio, None);
    assert_eq!(rep_24.inter_visit_zp_err, None);
    assert_eq!(rep_24.band_zeropoints.len(), 1);
    assert!(!rep_24.band_zeropoints[0].calibrated);
    assert_eq!(rep_24.band_zeropoints[0].calibration_stars, 0);
    assert_eq!(rep_24.band_zeropoints[0].zp_ratio_err, None);
    assert!(!rep_24.multi_visit_sources[0].same_filter_validated);

    // 2a-iii. Phase 2 (`det-v10`): MAD-clipped outlier rejection (27 steady near ZP=1.25 + 3 gross
    //         outliers at ZP=5.0 -> clips to 27 stars, reports positive zpRatioErr; AND 23 steady +
    //         3 outliers -> <25 surviving after clipping -> uncalibrated!) + zero-match pair emission!
    let mut base30 = Vec::new();
    for iy in 0..5 {
        for ix in 0..6 {
            base30.push((
                base30.len(),
                (ix as f64 - 2.5) * 350.0,
                (iy as f64 - 2.0) * 350.0,
            ));
        }
    }
    let cat_30_a: Vec<ArchiveStar> = base30
        .iter()
        .map(|&(i, u, v)| make_star(i, u, v, 1000.0, 60.0))
        .collect();
    let cat_30_b: Vec<ArchiveStar> = base30
        .iter()
        .map(|&(i, u, v)| {
            let f_b = if i < 3 {
                200.0 // ZP = 5.0 gross outlier
            } else {
                // Slight +-1.5% realistic scatter around ZP = 1.25 (flux_b ~ 800)
                800.0 * (1.0 + (((i % 5) as f32) - 2.0) * 0.0075)
            };
            make_star(i, u, v, f_b, 60.0)
        })
        .collect();
    let d_30a = root.join("zp_30_a");
    let d_30b = root.join("zp_30_b");
    write_cat_visit(
        &d_30a,
        Some("F146"),
        Some("F146"),
        "2026-11-01T00:00:00Z",
        &cat_30_a,
    );
    write_cat_visit(
        &d_30b,
        Some("F146"),
        Some("F146"),
        "2026-11-05T00:00:00Z",
        &cat_30_b,
    );
    let rep_30 = link_visits_cross_match(&[d_30a, d_30b], None).unwrap();
    assert_eq!(rep_30.band_zeropoints.len(), 1);
    assert!(rep_30.band_zeropoints[0].calibrated);
    assert_eq!(rep_30.band_zeropoints[0].calibration_stars, 27);
    assert!((rep_30.inter_visit_zp_ratio.unwrap() - 1.25).abs() < 0.01);
    assert!(rep_30.inter_visit_zp_err.unwrap() > 0.0);

    // 26 stars with 3 gross outliers -> only 23 survive MAD clipping (< 25) -> fail closed!
    let d_26a = root.join("zp_26_a");
    let d_26b = root.join("zp_26_b");
    write_cat_visit(
        &d_26a,
        Some("F146"),
        Some("F146"),
        "2026-11-01T00:00:00Z",
        &cat_30_a[..26],
    );
    write_cat_visit(
        &d_26b,
        Some("F146"),
        Some("F146"),
        "2026-11-05T00:00:00Z",
        &cat_30_b[..26],
    );
    let rep_26 = link_visits_cross_match(&[d_26a, d_26b], None).unwrap();
    assert!(!rep_26.band_zeropoints[0].calibrated);
    assert_eq!(rep_26.band_zeropoints[0].calibration_stars, 0);
    assert_eq!(rep_26.inter_visit_zp_ratio, None);

    // Zero-match same-filter visit pair MUST still emit BandZeropointPair with matched_stars=0!
    let cat_far: Vec<ArchiveStar> = base
        .iter()
        .map(|&(i, u, v)| {
            let mut s = make_star(i, u, v, 1000.0, 50.0);
            s.ra_deg = s.ra_deg.map(|r| r + 5.0);
            s
        })
        .collect();
    let d_far = root.join("zp_far");
    write_cat_visit(
        &d_far,
        Some("F146"),
        Some("F146"),
        "2026-11-05T00:00:00Z",
        &cat_far,
    );
    let rep_zero = link_visits_cross_match(&[d_zpa.clone(), d_far], None).unwrap();
    assert_eq!(
        rep_zero.band_zeropoints.len(),
        1,
        "Same-filter zero-match pair must still be explicitly reported in bandZeropoints"
    );
    assert_eq!(rep_zero.band_zeropoints[0].matched_stars, 0);
    assert_eq!(rep_zero.band_zeropoints[0].calibration_stars, 0);
    assert!(!rep_zero.band_zeropoints[0].calibrated);
    assert_eq!(rep_zero.band_zeropoints[0].zp_ratio, None);
    assert_eq!(rep_zero.band_zeropoints[0].zp_ratio_err, None);

    // P1 #5 regression: Duplicate Visit B match onto the SAME Visit A calibrator MUST NOT
    // count twice to spoof the 25-star gate (24 distinct Visit A stars + 1 duplicate = 24 -> uncalibrated)!
    let mut cat_dup_b: Vec<ArchiveStar> = base[..24]
        .iter()
        .map(|&(i, u, v)| make_star(i, u, v, 500.0, 50.0))
        .collect();
    // Place star #24 within 0.22" (2.0 px) of Visit A star #0 instead of Visit A star #24!
    let (_, u0, v0) = base[0];
    cat_dup_b.push(make_star(24, u0 + 1.8, v0, 500.0, 50.0));
    cat_dup_b.push(make_star(994, 50.0, 50.0, 100.0, 20.0));
    let d_dup_b = root.join("zp_dup_b");
    write_cat_visit(
        &d_dup_b,
        Some("F146"),
        Some("F146"),
        "2026-11-05T00:00:00Z",
        &cat_dup_b,
    );
    let rep_dup = link_visits_cross_match(&[d_zpa.clone(), d_dup_b], None).unwrap();
    assert_eq!(
        rep_dup.matched_star_pairs, 24,
        "Duplicate Visit B match to the same Visit A star must deduplicate 1-to-1 to 24 matches"
    );
    assert!(!rep_dup.band_zeropoints[0].calibrated);
    assert_eq!(rep_dup.band_zeropoints[0].calibration_stars, 0);
    assert_eq!(rep_dup.inter_visit_zp_ratio, None);
    assert!(!rep_dup.multi_visit_sources[0].same_filter_validated);

    // Additional #2 regression: Valid tiny ZP ratio (0.000001) must NOT round to 0.0!
    let cat_tiny_a: Vec<ArchiveStar> = base
        .iter()
        .map(|&(i, u, v)| make_star(i, u, v, 0.001, 50.0))
        .collect();
    let cat_tiny_b: Vec<ArchiveStar> = base
        .iter()
        .map(|&(i, u, v)| make_star(i, u, v, 1000.0, 50.0))
        .collect();
    let d_ta = root.join("zp_tiny_a");
    let d_tb = root.join("zp_tiny_b");
    write_cat_visit(
        &d_ta,
        Some("F146"),
        Some("F146"),
        "2026-11-01T00:00:00Z",
        &cat_tiny_a,
    );
    write_cat_visit(
        &d_tb,
        Some("F146"),
        Some("F146"),
        "2026-11-05T00:00:00Z",
        &cat_tiny_b,
    );
    let rep_tiny = link_visits_cross_match(&[d_ta, d_tb], None).unwrap();
    assert!(rep_tiny.band_zeropoints[0].calibrated);
    assert!(
        rep_tiny.inter_visit_zp_ratio.unwrap_or(0.0) > 0.0,
        "Tiny calibrated ZP ratio 1e-6 must not round down to 0.0: {:?}",
        rep_tiny.inter_visit_zp_ratio
    );

    // 2b. Missing zeropoint calibration (all matched steady stars below SNR 40 calibration gate)
    //     MUST NOT default to ZP=1.0 to fabricate sensitivityValidated / sameFilterValidated!
    let cat_lowsnr_a: Vec<ArchiveStar> = base
        .iter()
        .map(|&(i, u, v)| make_star(i, u, v, 1000.0, 20.0))
        .collect();
    let mut cat_lowsnr_b: Vec<ArchiveStar> = base
        .iter()
        .map(|&(i, u, v)| make_star(i, u, v, 2000.0, 20.0))
        .collect();
    cat_lowsnr_b.push(make_star(997, 50.0, 50.0, 500.0, 20.0));
    let d_lsa = root.join("zp_lowsnr_a");
    let d_lsb = root.join("zp_lowsnr_b");
    write_cat_visit(
        &d_lsa,
        Some("F146"),
        Some("F146"),
        "2026-11-01T00:00:00Z",
        &cat_lowsnr_a,
    );
    write_cat_visit(
        &d_lsb,
        Some("F146"),
        Some("F146"),
        "2026-11-05T00:00:00Z",
        &cat_lowsnr_b,
    );
    let rep_uncal = link_visits_cross_match(&[d_lsa, d_lsb], None).unwrap();
    assert_eq!(rep_uncal.multi_visit_sources.len(), 1);
    assert!(
        !rep_uncal.multi_visit_sources[0].same_filter_validated,
        "Uncalibrated zeropoint MUST NOT fabricate sameFilterValidated=true"
    );
    assert_eq!(
        rep_uncal.inter_visit_zp_ratio, None,
        "Uncalibrated zeropoint MUST report interVisitZpRatio = null, never unity 1.0"
    );
    assert_eq!(rep_uncal.band_zeropoints.len(), 1);
    assert!(!rep_uncal.band_zeropoints[0].calibrated);
    assert_eq!(rep_uncal.band_zeropoints[0].zp_ratio, None);

    // 2c. Exact unrounded ZP: true ZP = 1000/1250.0625 = 0.79996 (rounds to 0.8000!).
    //     Candidate flux 200 -> true normalized flux = 159.992 < 160 -> MUST BE SUPPRESSED!
    let mut cat_round_b: Vec<ArchiveStar> = base
        .iter()
        .map(|&(i, u, v)| make_star(i, u, v, 1250.0625, 50.0))
        .collect();
    cat_round_b.push(make_star(996, 50.0, 50.0, 200.0, 20.0));
    let d_rb = root.join("zp_round_b");
    write_cat_visit(
        &d_rb,
        Some("F146"),
        Some("F146"),
        "2026-11-05T00:00:00Z",
        &cat_round_b,
    );
    let rep_round = link_visits_cross_match(&[d_zpa, d_rb], None).unwrap();
    assert!(
        rep_round.cross_visit_new_sources.is_empty(),
        "Unrounded ZP normalized flux 159.992 < 160 MUST be suppressed, got {:?}",
        rep_round.cross_visit_new_sources
    );

    // 3. P1 #2: Missing manifest.filter MUST use epoch filter (F213) or UNKNOWN, NEVER fabricate F146!
    let mut cat_f213 = cat_zp_a.clone();
    cat_f213.push(make_star(777, 100.0, 100.0, 1500.0, 30.0));
    let d_f146 = root.join("flt_f146");
    let d_missing_man_f213 = root.join("flt_missing_man_f213");
    let d_unknown_a = root.join("flt_unk_a");
    let d_unknown_b = root.join("flt_unk_b");
    write_cat_visit(
        &d_f146,
        Some("F146"),
        Some("F146"),
        "2026-11-01T00:00:00Z",
        &cat_zp_a,
    );
    write_cat_visit(
        &d_missing_man_f213,
        None,
        Some("F213"),
        "2026-11-05T00:00:00Z",
        &cat_f213,
    );
    write_cat_visit(&d_unknown_a, None, None, "2026-11-01T00:00:00Z", &cat_zp_a);
    write_cat_visit(&d_unknown_b, None, None, "2026-11-05T00:00:00Z", &cat_f213);

    let rep_flt = link_visits_cross_match(&[d_f146, d_missing_man_f213], None).unwrap();
    assert_eq!(rep_flt.visits[1].filter, "F213");
    assert_eq!(rep_flt.multi_visit_sources.len(), 1);
    assert!(
        !rep_flt.multi_visit_sources[0].same_filter_validated,
        "Cross-filter F146 vs epoch-F213 MUST NOT fabricate sameFilterValidated=true"
    );
    let rep_unk = link_visits_cross_match(&[d_unknown_a, d_unknown_b], None).unwrap();
    assert_eq!(rep_unk.visits[0].filter, "UNKNOWN");
    assert_eq!(rep_unk.visits[1].filter, "UNKNOWN");
    assert!(!rep_unk.multi_visit_sources[0].same_filter_validated);

    // 4. P1 #4: 300 distinct sources across 3 visits (600 pairwise rows) MUST deduplicate BEFORE capping!
    let mut cat_300_b = cat_zp_a.clone();
    let mut cat_300_c = cat_zp_a.clone();
    for k in 0..300usize {
        let u = -800.0 + (k % 20) as f64 * 80.0 + 17.0;
        let v = -800.0 + (k / 20) as f64 * 80.0 + 23.0;
        cat_300_b.push(make_star(1000 + k, u, v, 1500.0, 25.0 + (k as f32) * 0.01));
        cat_300_c.push(make_star(2000 + k, u, v, 1600.0, 28.0 + (k as f32) * 0.01));
    }
    let d_300_a = root.join("dedup_a");
    let d_300_b = root.join("dedup_b");
    let d_300_c = root.join("dedup_c");
    write_cat_visit(
        &d_300_a,
        Some("F146"),
        Some("F146"),
        "2026-11-01T00:00:00Z",
        &cat_zp_a,
    );
    write_cat_visit(
        &d_300_b,
        Some("F146"),
        Some("F146"),
        "2026-11-05T00:00:00Z",
        &cat_300_b,
    );
    write_cat_visit(
        &d_300_c,
        Some("F146"),
        Some("F146"),
        "2026-11-10T00:00:00Z",
        &cat_300_c,
    );
    let rep_300 = link_visits_cross_match(&[d_300_a, d_300_b, d_300_c], None).unwrap();
    assert_eq!(
        rep_300.multi_visit_sources.len(),
        300,
        "All 300 distinct sources must survive deduplication before 500-row pairwise capping"
    );

    // 5. Bonus: Adversarial duplicate basenames `common`, `common`, `common#0` MUST get 3 unique labels!
    let l1 = root.join("p1/common");
    let l2 = root.join("p2/common");
    let l3 = root.join("p3/common#0");
    write_cat_visit(
        &l1,
        Some("F146"),
        Some("F146"),
        "2026-11-01T00:00:00Z",
        &cat_zp_a,
    );
    write_cat_visit(
        &l2,
        Some("F146"),
        Some("F146"),
        "2026-11-05T00:00:00Z",
        &cat_zp_a,
    );
    write_cat_visit(
        &l3,
        Some("F146"),
        Some("F146"),
        "2026-11-10T00:00:00Z",
        &cat_zp_a,
    );
    let rep_lbl = link_visits_cross_match(&[l1, l2, l3], None).unwrap();
    let uniq: HashSet<&str> = rep_lbl.visits.iter().map(|v| v.label.as_str()).collect();
    assert_eq!(
        uniq.len(),
        3,
        "Duplicate basenames including `common#0` must produce 3 unique labels: {:?}",
        rep_lbl.visits.iter().map(|v| &v.label).collect::<Vec<_>>()
    );

    let _ = fs::remove_dir_all(&root);
}
