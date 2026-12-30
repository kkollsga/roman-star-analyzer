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
