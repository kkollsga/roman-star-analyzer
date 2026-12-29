use roman_star_analyzer::archive::{
    ArchiveEpochEntry, ArchiveManifest, ArchiveStar, ExtractionProfile, RawStarEpoch, RomanArchive,
    ARCHIVE_SCHEMA_VERSION,
};
use roman_star_analyzer::share::{
    build_community_inventory, is_official_stsci_uri, is_valid_handle,
};
use roman_star_analyzer::timeseries::Affine2D;
use std::fs;
use std::path::PathBuf;

#[test]
fn share_security_validators_reject_spoofed_urls_and_unsafe_handles() {
    assert!(is_valid_handle("citizen_sci-42"));
    assert!(is_valid_handle("a"));
    assert!(!is_valid_handle(""));
    assert!(!is_valid_handle("a".repeat(25).as_str()));
    assert!(!is_valid_handle("../evil"));
    assert!(!is_valid_handle("<script>alert(1)</script>"));
    assert!(!is_valid_handle("name with space"));

    assert!(is_official_stsci_uri(
        "https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/r0105402002001002001_0001_wfi01_f146_cal.asdf"
    ));
    assert!(!is_official_stsci_uri(
        "http://stpubdata.s3.amazonaws.com/roman/public/1054/L2/test.asdf"
    ));
    assert!(!is_official_stsci_uri("file:///etc/passwd.asdf"));
    assert!(!is_official_stsci_uri(
        "https://evil.example.com/roman/public/1054/L2/test.asdf"
    ));
    assert!(!is_official_stsci_uri(
        "https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/../secret.asdf"
    ));
    assert!(!is_official_stsci_uri(
        "https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/test.asdf?foo=bar"
    ));
}

#[test]
fn build_inventory_never_publishes_unverified_shards() {
    let dir = PathBuf::from(format!("/tmp/roman_unverified_inv_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let shard = dir.join("fake_sector");
    let arc = RomanArchive::open_or_create(&shard).unwrap();
    let stars = vec![ArchiveStar {
        id: 0,
        x_ref: 100.0,
        y_ref: 100.0,
        ra_deg: Some(268.5),
        dec_deg: Some(-28.7),
        ref_flux_r15: 800.0,
        ref_flux_r25: 1000.0,
        ref_flux_r35: 1100.0,
        ref_snr: 80.0,
        fwhm_px: 1.9,
        sharpness: 0.7,
        roundness: 0.0,
        psf_chi2: 1.0,
        is_extended: false,
    }];
    let cat_digest = arc.save_catalog(&stars).unwrap();
    let recs = vec![RawStarEpoch {
        flux_r15: 800.0,
        flux_r25: 1000.0,
        flux_r35: 1100.0,
        err_r15: 2.0,
        err_r25: 2.5,
        err_r35: 3.0,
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
        flux_psf: 900.0,
        err_psf: 2.0,
        flux_dia: 900.0,
        err_dia: 2.0,
    }];
    let (epoch_file, payload_sha256, artifact_sha256) =
        arc.save_epoch_records("ep0", &recs).unwrap();
    let profile = ExtractionProfile::default();
    let mut m = ArchiveManifest {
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
        master_obs_id: "ep0".into(),
        master_stars_count: 1,
        total_detected_ref_stars: 1,
        stamps_archived: false,
        raw_bytes_ingested_total: 1000,
        archive_bytes_total: 0,
        compression_ratio: 0.0,
        epochs: vec![ArchiveEpochEntry {
            obs_id: "ep0".into(),
            source_uri:
                "https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/r0105402002001002001_0001_wfi01_f146_cal.asdf"
                    .into(),
            start_time: "2026-09-29T19:58:33Z".into(),
            hours_since_start: 0.0,
            filter: Some("F146".into()),
            detector: Some("WFI01".into()),
            conversion_megajanskys: Some(0.215),
            raw_bytes: 1000,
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
            matched_align_stars: 1,
            alignment_accepted: true,
            global_sky_bg: 10.0,
            zeropoint_r25_est: 1.0,
        }],
    };
    arc.save_manifest(&mut m).unwrap();

    // Without a valid snapshot-bound `verification.json` receipt, inventory MUST skip it!
    let out_inv = dir.join("inv.json");
    let inv = build_community_inventory(std::slice::from_ref(&dir), &out_inv).unwrap();
    assert_eq!(
        inv.total_sectors, 0,
        "Unverified shard without snapshot-bound verification.json must NEVER be published!"
    );
    let _ = fs::remove_dir_all(&dir);
}
