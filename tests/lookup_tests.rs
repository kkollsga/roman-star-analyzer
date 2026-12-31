use roman_star_analyzer::archive::{
    ApertureChoice, ArchiveEpochEntry, ArchiveManifest, ArchiveStar, ExtractionProfile,
    RawStarEpoch, RomanArchive, ARCHIVE_SCHEMA_VERSION,
};
use roman_star_analyzer::lookup::{lookup_object, render_dossier_html, LookupConfig};
use roman_star_analyzer::registry::{
    compute_sky_coords_3d, format_candidate_id, format_sexagesimal_j2000, CandidateRegistry,
    CandidateRegistryEntry, GaiaMatch, VsxMatch,
};
use roman_star_analyzer::timeseries::Affine2D;
use std::fs;
use std::path::PathBuf;

fn build_synthetic_archive(root: &std::path::Path) -> PathBuf {
    let _ = fs::remove_dir_all(root);
    let arc = RomanArchive::open_or_create(root).unwrap();

    let stars = vec![
        ArchiveStar {
            id: 0,
            x_ref: 100.0,
            y_ref: 100.0,
            ra_deg: Some(80.507708),
            dec_deg: Some(-69.541833),
            ref_flux_r15: 80.0,
            ref_flux_r25: 100.0,
            ref_flux_r35: 110.0,
            ref_snr: 120.0,
            fwhm_px: 2.1,
            sharpness: 0.72,
            roundness: 0.04,
            psf_chi2: 1.1,
            is_extended: false,
        },
        ArchiveStar {
            id: 1,
            x_ref: 150.0,
            y_ref: 140.0,
            ra_deg: Some(80.512000),
            dec_deg: Some(-69.543000),
            ref_flux_r15: 75.0,
            ref_flux_r25: 95.0,
            ref_flux_r35: 105.0,
            ref_snr: 110.0,
            fwhm_px: 2.0,
            sharpness: 0.74,
            roundness: 0.02,
            psf_chi2: 1.0,
            is_extended: false,
        },
    ];
    let cat_digest = arc.save_catalog(&stars).unwrap();
    let profile = ExtractionProfile::default();
    let mut epochs = Vec::new();
    for ei in 0..10usize {
        let dip = if ei == 4 || ei == 5 { 0.85 } else { 1.0 };
        let recs = vec![
            RawStarEpoch {
                flux_r15: 80.0 * dip,
                flux_r25: 100.0 * dip,
                flux_r35: 110.0 * dip,
                err_r15: 0.8,
                err_r25: 0.9,
                err_r35: 1.1,
                sky_bg: 1.2,
                sky_rms: 0.3,
                dx_px: 0.01,
                dy_px: -0.02,
                dq_r15: 0,
                dq_r25: 0,
                dq_r35: 0,
                flags: RawStarEpoch::FLAG_IN_BOUNDS
                    | RawStarEpoch::FLAG_CLEAN_R15
                    | RawStarEpoch::FLAG_CLEAN_R25
                    | RawStarEpoch::FLAG_CLEAN_R35,
                ..Default::default()
            },
            RawStarEpoch {
                flux_r15: 75.0,
                flux_r25: 95.0,
                flux_r35: 105.0,
                err_r15: 0.7,
                err_r25: 0.8,
                err_r35: 1.0,
                sky_bg: 1.2,
                sky_rms: 0.3,
                dx_px: 0.0,
                dy_px: 0.0,
                dq_r15: 0,
                dq_r25: 0,
                dq_r35: 0,
                flags: RawStarEpoch::FLAG_IN_BOUNDS
                    | RawStarEpoch::FLAG_CLEAN_R15
                    | RawStarEpoch::FLAG_CLEAN_R25
                    | RawStarEpoch::FLAG_CLEAN_R35,
                ..Default::default()
            },
        ];
        let obs_id = format!("obs_syn_{ei:02}");
        let (rel, pay_sha, art_sha) = arc.save_epoch_records(&obs_id, &recs).unwrap();
        epochs.push(ArchiveEpochEntry {
            obs_id,
            source_uri: "synthetic://test".into(),
            start_time: format!("2026-10-01T{ei:02}:00:00Z"),

            mid_time: None,

            exp_time_s: None,
            hours_since_start: ei as f64,
            filter: Some("F146".into()),
            detector: Some("WFI01".into()),
            raw_bytes: 1_000_000,
            input_sha256: "00".repeat(32),
            input_etag: None,
            input_version_id: None,
            conversion_megajanskys: None,
            payload_sha256: pay_sha,
            artifact_sha256: art_sha,
            epoch_file: rel,
            stamp_file: None,
            stamp_sha256: None,
            transient_file: None,
            transient_sha256: None,
            transient_count: None,
            affine: Affine2D::identity(),
            shift_x: 0.0,
            shift_y: 0.0,
            rotation_arcsec: 0.0,
            align_rms_px: 0.04,
            matched_align_stars: 100,
            alignment_accepted: true,
            global_sky_bg: 1.2,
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
        extractor_version: "0.3.0".into(),
        profile_digest: profile.digest(),
        extraction_profile: profile,
        catalog_digest: cat_digest.clone(),
        snapshot_digest: String::new(),
        filter: Some("F146".into()),
        detector: Some("WFI01".into()),
        ra_v1: Some(80.5),
        dec_v1: Some(-69.5),
        pixel_scale_arcsec: 0.11,
        pixel_area_sr: 2.84e-13,
        stamp_size: 15,
        master_obs_id: "obs_syn_00".into(),
        master_stars_count: stars.len(),
        total_detected_ref_stars: stars.len(),
        stamps_archived: false,
        transients_archived: false,
        ref_frame_digest: None,
        master_dia_digest: None,
        ref_diff_bootstrap_obs_ids: None,
        saturated_cores: None,
        raw_bytes_ingested_total: 10_000_000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs,
    };
    arc.save_manifest(&mut manifest).unwrap();

    // Write a local candidate_registry.json binding star #0 to a Gaia DR3 & VSX entry.
    let gaia = GaiaMatch {
        source_id: "4657986835433208192".into(),
        sep_arcsec: 0.02,
        ra_deg: 80.507708,
        dec_deg: -69.541833,
        pmra_mas_yr: None,
        pmdec_mas_yr: None,
        g_mag: Some(17.55),
        bp_rp: Some(-0.006),
        parallax_mas: Some(0.5),
        parallax_err_mas: Some(0.05),
        teff_k: Some(9800.0),
        logg: Some(4.2),
        distance_pc: Some(1980.0),
        phot_variable_flag: Some("NOT_AVAILABLE".into()),
    };
    let reg = CandidateRegistry {
        schema_version: 1,
        archive_dir: root.display().to_string(),
        catalog_digest: cat_digest,
        snapshot_digest: manifest.snapshot_digest,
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
        known_variables: 1,
        novel_candidates: 0,
        catalog_errors: 0,
        entries: vec![CandidateRegistryEntry {
            star_id: 0,
            candidate_id: format_candidate_id(80.507708, -69.541833),
            j2000_coord: format_sexagesimal_j2000(80.507708, -69.541833),
            ra_deg: 80.507708,
            dec_deg: -69.541833,
            coords_3d: Some(compute_sky_coords_3d(80.507708, -69.541833, Some(&gaia))),
            classification: "eclipsing_binary".into(),
            vetting_status: "PASS".into(),
            novelty_status: "KNOWN_VARIABLE".into(),
            host_classification: "main_sequence_dwarf".into(),
            median_ab_mag: 17.8,
            amplitude_mag: 0.18,
            von_neumann_eta: 0.45,
            event_centroid_shift_px: 0.02,
            bls_depth_pct: Some(15.0),
            bls_snr: Some(12.0),
            gaia_dr3: Some(gaia),
            two_mass: None,
            vsx: Some(VsxMatch {
                name: "SYN-LMC-ECL-001".into(),
                var_type: "E".into(),
                period_days: Some(0.45),
                max_mag: None,
                min_mag: None,
                sep_arcsec: 0.03,
            }),
            confirmed_exoplanet: None,
        }],
    };
    fs::write(
        arc.analysis_dir().join("candidate_registry.json"),
        serde_json::to_string_pretty(&reg).unwrap(),
    )
    .unwrap();
    root.to_path_buf()
}

#[test]
fn offline_lookup_matches_by_gaia_vsx_candidate_id_coords_and_renders_html() {
    let root = std::env::temp_dir().join("roman_lookup_offline_test");
    let arc_dir = build_synthetic_archive(&root);

    let cfg = LookupConfig {
        radius_arcsec: 2.0,
        aperture: ApertureChoice::R25,
        allow_online_resolve: false,
        enrich_online: false,
        fetch_rgb_cutouts: false,
        roman_native_cutout: false,
        roman_rgb_sources: None,
        image_db_dir: None,
    };

    for q in [
        "Gaia DR3 4657986835433208192",
        "4657986835433208192",
        "SYN-LMC-ECL-001",
        "RSA J052201.85-693230.6",
        "80.507708 -69.541833",
        "#0",
    ] {
        let dossier = lookup_object(std::slice::from_ref(&arc_dir), q, &cfg)
            .unwrap_or_else(|e| panic!("lookup failed for '{q}': {e}"));
        assert_eq!(dossier.star_id, 0);
        assert_eq!(dossier.epochs_count, 10);
        assert_eq!(dossier.light_curve.len(), 10);
        assert!((dossier.light_curve[4].rel_flux_r25 - 0.85).abs() < 0.01);
        assert_eq!(dossier.coords_3d.distance_source, "gaia_parallax");
        assert_eq!(dossier.coords_3d.distance_pc, Some(2000.0));
        assert!(dossier.coords_3d.galactocentric_xyz_pc.is_some());
        assert_eq!(dossier.comparison_stars.len(), 1);
        assert_eq!(dossier.aperture_used, "r25");
        assert!(dossier.light_curve[4].dq_clean_primary);
        assert!((dossier.light_curve[4].rel_flux_primary - 0.85).abs() < 0.01);
    }

    // Verify requesting `--aperture psf` ignores any cached r25 packet and exposes PSF primary series!
    let psf_cfg = LookupConfig {
        aperture: ApertureChoice::Psf,
        ..cfg.clone()
    };
    let psf_dossier = lookup_object(std::slice::from_ref(&arc_dir), "#0", &psf_cfg)
        .expect("PSF lookup should succeed");
    assert_eq!(psf_dossier.aperture_used, "psf");
    assert_ne!(
        psf_dossier.classification, "transit_candidate",
        "Deep eclipsing binary dip must never be misclassified as transit_candidate"
    );

    // Verify interactive HTML dossier renders cleanly with embedded data, 3D map, and RGB cutouts.
    let dossier = lookup_object(&[arc_dir], "Gaia DR3 4657986835433208192", &cfg).unwrap();
    assert_eq!(dossier.sky_cutouts.len(), 3);
    assert!(dossier.sky_cutouts[0].url.contains("hips2fits"));
    let html = render_dossier_html(&dossier);
    assert!(html.contains("<!DOCTYPE html>"));
    assert!(html.contains("4657986835433208192"));
    assert!(html.contains("SYN-LMC-ECL-001"));
    assert!(html.contains("RSA J052201.85-693230.6"));
    assert!(html.contains("Top-Down Milky Way Plane"));
    assert!(html.contains("Live Multi-Survey RGB Sky Cutouts"));
    assert!(html.contains("pixelLoopCanvas"));
    assert!(html.contains("Isolated Star Pixel Timeline (Loop)"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn discover_archives_recurses_and_rcts1_staleness_guard_falls_back_cleanly() {
    use roman_star_analyzer::lookup::discover_archives;
    use roman_star_analyzer::tsdb::{pack_archive_to_rcts1, rcts1_matches_manifest};

    let root = std::env::temp_dir().join(format!("roman_lookup_nested_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let nested = root
        .join("contributions")
        .join("lmc_f1_wfi01")
        .join("alice");
    build_synthetic_archive(&nested);

    // 1. Recursive discovery finds 2-level nested `contributions/<sector>/<handle>/`
    let found = discover_archives(&[root.join("contributions")]).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0], nested);

    // 2. Pack RCTS1 + sidecar meta -> valid match
    let arc = RomanArchive::open_existing(&nested).unwrap();
    pack_archive_to_rcts1(&arc).unwrap();
    let mut manifest = arc.load_manifest().unwrap();
    assert!(rcts1_matches_manifest(&arc, &manifest));

    // 3. Simulate incremental epoch append WITHOUT repacking timeseries.rcts1
    let mut extra_ep = manifest.epochs[9].clone();
    extra_ep.obs_id = "syn_ep_010".to_string();
    extra_ep.hours_since_start = 10.0;
    let recs = arc
        .load_epoch_records(&manifest.epochs[0].epoch_file)
        .unwrap();
    let (ef, psha, asha) = arc.save_epoch_records("syn_ep_010", &recs).unwrap();
    extra_ep.epoch_file = ef;
    extra_ep.payload_sha256 = psha;
    extra_ep.artifact_sha256 = asha;
    manifest.epochs.push(extra_ep);
    arc.save_manifest(&mut manifest).unwrap();

    // Sidecar guard MUST detect staleness immediately and fall back to epochs/*.rce3.lz4!
    assert!(
        !rcts1_matches_manifest(&arc, &manifest),
        "Stale timeseries.rcts1 must be rejected after epoch append"
    );

    // 4. Offline lookup returns all 11 epochs (NOT stale 10 from RCTS1) and never fetches remote cutouts!
    let cfg = LookupConfig {
        radius_arcsec: 2.0,
        aperture: ApertureChoice::R25,
        allow_online_resolve: false,
        enrich_online: false,
        fetch_rgb_cutouts: false,
        roman_native_cutout: true,
        roman_rgb_sources: Some([
            "https://example.invalid/b.asdf".into(),
            "https://example.invalid/g.asdf".into(),
            "https://example.invalid/r.asdf".into(),
        ]),
        image_db_dir: None,
    };
    let dossier = lookup_object(&[root.join("contributions")], "#0", &cfg).unwrap();
    assert_eq!(dossier.epochs_count, 11);
    assert_eq!(dossier.light_curve.len(), 11);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn rcts1_excludes_dq_invalid_baselines_detects_swapped_file_and_offline_blocks_s3_and_truncated_cache(
) {
    use roman_star_analyzer::cutout::materialize_asdf_cached_with_policy;
    use roman_star_analyzer::tsdb::{pack_archive_to_rcts1, rcts1_matches_manifest};

    let root = std::env::temp_dir().join(format!("roman_rcts_dq_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    // Build an archive where star #0 has 6 DQ-invalid extreme-flux epochs (flux=100) and 4 clean epochs (flux=1000)
    let arc_a = root.join("arc_a");
    let arc = RomanArchive::open_or_create(&arc_a).unwrap();
    let stars = vec![
        ArchiveStar {
            id: 0,
            x_ref: 100.0,
            y_ref: 100.0,
            ra_deg: Some(268.5),
            dec_deg: Some(-28.7),
            ref_flux_r15: 800.0,
            ref_flux_r25: 1000.0,
            ref_flux_r35: 1100.0,
            ref_snr: 100.0,
            fwhm_px: 1.9,
            sharpness: 0.7,
            roundness: 0.0,
            psf_chi2: 1.0,
            is_extended: false,
        },
        ArchiveStar {
            id: 1,
            x_ref: 200.0,
            y_ref: 200.0,
            ra_deg: Some(268.51),
            dec_deg: Some(-28.71),
            ref_flux_r15: 800.0,
            ref_flux_r25: 1000.0,
            ref_flux_r35: 1100.0,
            ref_snr: 100.0,
            fwhm_px: 1.9,
            sharpness: 0.7,
            roundness: 0.0,
            psf_chi2: 1.0,
            is_extended: false,
        },
    ];
    let cat_digest = arc.save_catalog(&stars).unwrap();
    let profile = ExtractionProfile::default();
    let mut m = ArchiveManifest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        extractor_version: env!("CARGO_PKG_VERSION").to_string(),
        profile_digest: profile.digest(),
        extraction_profile: profile,
        catalog_digest: cat_digest,
        snapshot_digest: String::new(),
        filter: Some("F146".into()),
        detector: Some("WFI03".into()),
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
        raw_bytes_ingested_total: 10_000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: Vec::new(),
    };
    for ei in 0..10usize {
        let dirty = ei >= 4;
        let recs = vec![
            RawStarEpoch {
                flux_r15: if dirty { 100.0 } else { 800.0 },
                flux_r25: if dirty { 100.0 } else { 1000.0 },
                flux_r35: if dirty { 100.0 } else { 1100.0 },
                err_r15: 2.0,
                err_r25: 2.5,
                err_r35: 3.0,
                sky_bg: 10.0,
                sky_rms: 0.5,
                dx_px: 0.0,
                dy_px: 0.0,
                dq_r15: if dirty { 4 } else { 0 },
                dq_r25: if dirty { 4 } else { 0 },
                dq_r35: if dirty { 4 } else { 0 },
                flags: if dirty {
                    RawStarEpoch::FLAG_IN_BOUNDS
                } else {
                    RawStarEpoch::FLAG_IN_BOUNDS
                        | RawStarEpoch::FLAG_CLEAN_R15
                        | RawStarEpoch::FLAG_CLEAN_R25
                        | RawStarEpoch::FLAG_CLEAN_R35
                },
                flux_psf: 1000.0,
                err_psf: 2.0,
                flux_dia: 1000.0,
                err_dia: 2.0,
            },
            RawStarEpoch {
                flux_r15: 200.0,
                flux_r25: 250.0,
                flux_r35: 275.0,
                err_r15: 2.0,
                err_r25: 2.5,
                err_r35: 3.0,
                sky_bg: 10.0,
                sky_rms: 0.5,
                dx_px: 0.0,
                dy_px: 0.0,
                dq_r15: 4,
                dq_r25: 4,
                dq_r35: 4,
                flags: RawStarEpoch::FLAG_IN_BOUNDS,
                flux_psf: 250.0,
                err_psf: 2.0,
                flux_dia: 250.0,
                err_dia: 2.0,
            },
        ];
        let obs_id = format!("ep_{ei:03}");
        let (ef, psha, asha) = arc.save_epoch_records(&obs_id, &recs).unwrap();
        m.epochs.push(ArchiveEpochEntry {
            obs_id,
            source_uri: format!("https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/r_{ei:04}_wfi03_f146_cal.asdf"),
            start_time: format!("2026-09-29T{:02}:00:00Z", 10 + ei),

            mid_time: None,

            exp_time_s: None,
            hours_since_start: ei as f64,
            filter: Some("F146".into()),
            detector: Some("WFI03".into()),
            conversion_megajanskys: Some(0.215),
            raw_bytes: 1000,
            input_sha256: format!("{:02x}", ei).repeat(32),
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
            matched_align_stars: 2,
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

    let cfg = LookupConfig {
        radius_arcsec: 2.0,
        aperture: ApertureChoice::R25,
        allow_online_resolve: false,
        enrich_online: false,
        fetch_rgb_cutouts: false,
        roman_native_cutout: false,
        roman_rgb_sources: None,
        image_db_dir: None,
    };

    // Unpacked lookup vs packed RCTS1 lookup MUST agree for BOTH partial-clean (#0) AND zero-clean (#1)!
    let unpacked_0 = lookup_object(std::slice::from_ref(&arc_a), "#0", &cfg).unwrap();
    let unpacked_1 = lookup_object(std::slice::from_ref(&arc_a), "#1", &cfg).unwrap();
    pack_archive_to_rcts1(&arc).unwrap();
    assert!(rcts1_matches_manifest(&arc, &m));
    let packed_0 = lookup_object(std::slice::from_ref(&arc_a), "#0", &cfg).unwrap();
    let packed_1 = lookup_object(std::slice::from_ref(&arc_a), "#1", &cfg).unwrap();
    assert!(
        (unpacked_0.light_curve[0].rel_flux_r25 - packed_0.light_curve[0].rel_flux_r25).abs()
            < 0.002,
        "Packed RCTS1 rel_flux_r25 ({}) disagreed with unpacked ({})",
        packed_0.light_curve[0].rel_flux_r25,
        unpacked_0.light_curve[0].rel_flux_r25
    );
    assert!(
        (unpacked_1.light_curve[0].rel_flux_r25 - packed_1.light_curve[0].rel_flux_r25).abs()
            < 0.002,
        "Zero-clean-epoch packed RCTS1 rel_flux_r25 ({}) disagreed with unpacked ({})",
        packed_1.light_curve[0].rel_flux_r25,
        unpacked_1.light_curve[0].rel_flux_r25
    );
    assert!(
        (unpacked_1.light_curve[0].rel_flux_r35 - packed_1.light_curve[0].rel_flux_r35).abs()
            < 0.002,
        "Zero-clean-epoch packed RCTS1 rel_flux_r35 ({}) disagreed with unpacked ({})",
        packed_1.light_curve[0].rel_flux_r35,
        unpacked_1.light_curve[0].rel_flux_r35
    );

    // Swapping timeseries.rcts1 payload hash in header MUST be detected and rejected!
    let rcts_path = arc_a.join("timeseries.rcts1");
    let mut raw_rcts = fs::read(&rcts_path).unwrap();
    raw_rcts[48] ^= 0xFF; // flip byte in header payload_sha256
    fs::write(&rcts_path, &raw_rcts).unwrap();
    assert!(
        !rcts1_matches_manifest(&arc, &m),
        "Swapped/mismatched RCTS1 payload_sha256 must be rejected!"
    );

    // Strict offline download boundary blocks `s3://`, garbage caches of ANY size,
    // missing `#ASDF ` signature, AND truncated ASDF files whose `data` block is missing!
    let cache_dir = root.join("raw_cache");
    fs::create_dir_all(&cache_dir).unwrap();
    fs::write(cache_dir.join("trunc.asdf"), b"too small").unwrap();
    fs::write(cache_dir.join("trunc_64k.asdf"), vec![b'#'; 65_536]).unwrap();

    // Build a synthetic ASDF with `err` in block 0 (present) and `data` in block 1 (missing!)
    let mut partial_asdf = Vec::new();
    let yaml_body = concat!(
        "#ASDF 1.0.0\n",
        "%YAML 1.1\n",
        "---\n",
        "roman:\n",
        "  err: !core/ndarray-1.0.0\n",
        "    source: 0\n",
        "    datatype: float32\n",
        "    byteorder: little\n",
        "    shape: [4, 4]\n",
        "  data: !core/ndarray-1.0.0\n",
        "    source: 1\n",
        "    datatype: float32\n",
        "    byteorder: little\n",
        "    shape: [4, 4]\n",
        "...\n"
    );
    partial_asdf.extend_from_slice(yaml_body.as_bytes());
    let mut blk_hdr = vec![0u8; 54];
    blk_hdr[0..4].copy_from_slice(b"\xD3BLK");
    blk_hdr[4..6].copy_from_slice(&48u16.to_be_bytes());
    let payload_sz = 64u64; // 4x4 float32
    blk_hdr[6 + 8..6 + 16].copy_from_slice(&payload_sz.to_be_bytes());
    blk_hdr[6 + 16..6 + 24].copy_from_slice(&payload_sz.to_be_bytes());
    blk_hdr[6 + 24..6 + 32].copy_from_slice(&payload_sz.to_be_bytes());
    partial_asdf.extend_from_slice(&blk_hdr);
    partial_asdf.extend_from_slice(&[0u8; 64]);
    fs::write(cache_dir.join("missing_data_block.asdf"), &partial_asdf).unwrap();

    // Also build a complete 2-block ASDF (valid), then strip its `#ASDF ` signature (invalid)
    let mut complete_asdf = partial_asdf.clone();
    complete_asdf.extend_from_slice(&blk_hdr);
    complete_asdf.extend_from_slice(&[0u8; 64]);
    fs::write(cache_dir.join("complete_ok.asdf"), &complete_asdf).unwrap();
    let mut no_sig_asdf = complete_asdf.clone();
    no_sig_asdf[0..6].copy_from_slice(b"XXXXXX");
    fs::write(cache_dir.join("no_sig.asdf"), &no_sig_asdf).unwrap();

    assert!(
        materialize_asdf_cached_with_policy(
            "https://example.invalid/complete_ok.asdf",
            &cache_dir,
            false
        )
        .is_ok(),
        "Complete valid cached ASDF should succeed offline"
    );
    for src in [
        "s3://stpubdata/roman/public/foo.asdf",
        "https://example.invalid/trunc.asdf",
        "https://example.invalid/trunc_64k.asdf",
        "https://example.invalid/missing_data_block.asdf",
        "https://example.invalid/no_sig.asdf",
    ] {
        let err = materialize_asdf_cached_with_policy(src, &cache_dir, false);
        assert!(err.is_err(), "Expected offline rejection for {src}");
        assert_eq!(
            err.unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn inverse_wcs_and_lupton_rgb_png_encoding_work() {
    use roman_star_analyzer::cutout::{encode_rgb_png, tone_map_lupton_rgb};
    use roman_star_analyzer::io::asdf::AsdfWcs;

    let wcs = AsdfWcs::FitsTan {
        crpix: [2044.0, 2044.0],
        crval: [268.5, -28.6],
        cdelt: [-0.11 / 3600.0, 0.11 / 3600.0],
        pc: [[1.0, 0.0], [0.0, 1.0]],
    };
    let (ra, dec) = wcs.pixel_to_sky(1234.5, 2987.25);
    let (x, y) = wcs
        .sky_to_pixel(ra, dec, 4088, 4088)
        .expect("inverse WCS should converge");
    assert!((x - 1234.5).abs() < 1e-3, "x mismatch: {x}");
    assert!((y - 2987.25).abs() < 1e-3, "y mismatch: {y}");

    // Synthesize a 16x16 field with a blue star at (4,4) and a red star at (11,11).
    let mut b = vec![1.0f32; 256];
    let mut g = vec![1.0f32; 256];
    let mut r = vec![1.0f32; 256];
    b[4 * 16 + 4] = 80.0;
    g[4 * 16 + 4] = 20.0;
    r[4 * 16 + 4] = 5.0;
    b[11 * 16 + 11] = 5.0;
    g[11 * 16 + 11] = 20.0;
    r[11 * 16 + 11] = 80.0;

    let rgb = tone_map_lupton_rgb(&b, &g, &r, 7.0, 2.0);
    // Blue star must have B > R; red star must have R > B.
    let bp = (4 * 16 + 4) * 3;
    let rp = (11 * 16 + 11) * 3;
    assert!(rgb[bp + 2] > rgb[bp], "blue star should be blue");
    assert!(rgb[rp] > rgb[rp + 2], "red star should be red");

    let png = encode_rgb_png(&rgb, 16, 16).expect("PNG should encode");
    assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
}
