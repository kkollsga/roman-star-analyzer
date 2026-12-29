use roman_star_analyzer::config::{Preset, TileBounds};
use roman_star_analyzer::detect::peaks::sort_u64_radix_64;
use roman_star_analyzer::detect::{
    detect_stars_linear, detect_stars_rgb, LinearDetectConfig, Scratch,
};
use roman_star_analyzer::io::asdf::AsdfWcs;

fn paint_gaussian_star_rgb(
    rgb: &mut [u8],
    w: usize,
    h: usize,
    cx: f32,
    cy: f32,
    amp: [f32; 3],
    sigma: f32,
) {
    let inv2s2 = 1.0 / (2.0 * sigma * sigma);
    for y in 0..h {
        for x in 0..w {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let g = (-(dx * dx + dy * dy) * inv2s2).exp();
            let p = (y * w + x) * 3;
            for c in 0..3 {
                let v = (rgb[p + c] as f32 + amp[c] * g).clamp(0.0, 255.0);
                rgb[p + c] = v.round() as u8;
            }
        }
    }
}

#[test]
fn detects_synthetic_rgb_stars_and_colors() {
    let w = 128;
    let h = 128;
    let mut rgb = vec![12u8; w * h * 3];

    paint_gaussian_star_rgb(&mut rgb, w, h, 30.0, 30.0, [90.0, 140.0, 230.0], 1.3);
    paint_gaussian_star_rgb(&mut rgb, w, h, 90.0, 30.0, [200.0, 200.0, 200.0], 1.3);
    paint_gaussian_star_rgb(&mut rgb, w, h, 30.0, 90.0, [215.0, 185.0, 130.0], 1.3);
    paint_gaussian_star_rgb(&mut rgb, w, h, 90.0, 90.0, [235.0, 110.0, 60.0], 1.3);

    let bounds = TileBounds {
        w,
        h,
        trim_left: 4,
        trim_top: 4,
        content_w: w - 8,
        content_h: h - 8,
    };
    let mut scratch = Scratch::new();
    let res = detect_stars_rgb(&rgb, bounds, Preset::BALANCED, &mut scratch);

    assert_eq!(res.count, 4);
    assert_eq!(res.blue, 1);
    assert_eq!(res.white, 1);
    assert_eq!(res.warm, 1);
    assert_eq!(res.red, 1);
}

#[test]
fn rejects_linear_diffraction_ridge() {
    let w = 128;
    let h = 128;
    let mut rgb = vec![10u8; w * h * 3];

    for x in 0..w {
        let p = (64 * w + x) * 3;
        rgb[p] = 160;
        rgb[p + 1] = 160;
        rgb[p + 2] = 160;
    }

    let bounds = TileBounds {
        w,
        h,
        trim_left: 4,
        trim_top: 4,
        content_w: w - 8,
        content_h: h - 8,
    };
    let mut scratch = Scratch::new();
    let res = detect_stars_rgb(&rgb, bounds, Preset::BALANCED, &mut scratch);
    assert_eq!(res.count, 0, "linear ridge should be rejected");
}

#[test]
fn radix_sort_matches_std_sort() {
    let mut keys = Vec::new();
    let mut tmp = vec![0u64; 512];
    for i in 0..512u32 {
        let val = 4.0f32 + ((i * 37) % 240) as f32 + (i % 7) as f32 * 0.125;
        keys.push(((!val.to_bits() as u64) << 32) | i as u64);
    }
    let mut expected = keys.clone();
    expected.sort_unstable();

    sort_u64_radix_64(&mut keys, &mut tmp);
    assert_eq!(keys, expected);
}

#[test]
fn detects_subpixel_centroids_and_deblends_faint_companion() {
    let w = 160;
    let h = 160;
    let mut flux = vec![1.5f32; w * h];
    let err = vec![0.12f32; w * h];

    for (i, px) in flux.iter_mut().enumerate() {
        let n = ((i.wrapping_mul(1103515245).wrapping_add(12345) >> 16) & 0xFF) as f32 / 255.0;
        *px += (n - 0.5) * 0.16;
    }

    // Add NaN masked border.
    for y in 0..h {
        flux[y * w] = f32::NAN;
    }

    let sigma = 1.15f32;
    let inv2s2 = 1.0 / (2.0 * sigma * sigma);
    let mut add_star = |cx: f32, cy: f32, amp: f32| {
        for y in 0..h {
            for x in 0..w {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                flux[y * w + x] += amp * (-(dx * dx + dy * dy) * inv2s2).exp();
            }
        }
    };

    // Bright primary at sub-pixel (50.3, 60.2) + faint companion 2.8 px away in its wing!
    add_star(50.3, 60.2, 60.0);
    add_star(53.1, 60.2, 4.5);
    // Clean isolated star at (110.4, 90.3).
    add_star(110.4, 90.3, 22.0);

    let cfg = LinearDetectConfig {
        k_sigma: 5.0,
        deblend_passes: 2,
        ..Default::default()
    };
    let out = detect_stars_linear(&flux, Some(&err), None, None, w, h, cfg);

    assert!(
        out.stars.len() >= 3,
        "expected primary + faint companion + isolated star, got {}",
        out.stars.len()
    );

    // Verify sub-pixel centroid accuracy on the isolated star (110.4, 90.3).
    let iso = out
        .stars
        .iter()
        .find(|s| (s.x - 110.4).abs() < 0.3 && (s.y - 90.3).abs() < 0.3)
        .expect("isolated star should have sub-pixel accuracy < 0.3 px");
    assert!(iso.ab_mag.is_some());
    assert!(iso.fwhm_px > 1.5 && iso.fwhm_px < 4.5);
}

#[test]
fn wcs_tan_projection_matches_roman_skycell_center() {
    let wcs = AsdfWcs::FitsTan {
        crpix: [103299.5, 79299.5],
        crval: [266.53846153846155, -27.486426250381285],
        cdelt: [1.5277777777777777e-05, 1.5277777777777777e-05],
        pc: [[-1.0, 0.0], [0.0, 1.0]],
    };
    let (ra, dec) = wcs.pixel_to_sky(2499.5, 2499.5);
    assert!((ra - 268.29256).abs() < 0.01, "ra={ra}");
    assert!((dec - (-28.64830)).abs() < 0.01, "dec={dec}");
}

#[test]
fn wcs_roman_l2_gwcs_matches_official_s_region_corners() {
    use roman_star_analyzer::io::asdf::{RomanGwcs, TpAffineCorrection};

    let gwcs = AsdfWcs::RomanGwcs(Box::new(RomanGwcs {
        shift_x: -2043.5,
        shift_y: -2043.5,
        poly_x: vec![
            vec![
                0.0,
                0.000329679259,
                -5.88163704e-09,
                -4.13462138e-12,
                -3.1193014e-16,
                4.99708856e-19,
            ],
            vec![
                0.110242573,
                1.42208487e-07,
                -3.1498263e-12,
                1.82362627e-16,
                -1.58793621e-19,
                0.0,
            ],
            vec![
                -3.09458235e-08,
                -5.08804706e-13,
                1.81748047e-16,
                1.66276369e-19,
                0.0,
                0.0,
            ],
            vec![
                -7.99210271e-12,
                1.63488493e-16,
                -1.08522729e-19,
                0.0,
                0.0,
                0.0,
            ],
            vec![-8.58587501e-17, -4.57945147e-20, 0.0, 0.0, 0.0, 0.0],
            vec![7.06914739e-19, 0.0, 0.0, 0.0, 0.0, 0.0],
        ],
        poly_y: vec![
            vec![
                0.0,
                0.108143968,
                2.06210608e-07,
                -7.09441512e-12,
                9.24708098e-16,
                1.75261041e-19,
            ],
            vec![
                0.000296848126,
                -1.7777199e-08,
                -1.66509343e-12,
                -2.43315804e-16,
                1.49544865e-19,
                0.0,
            ],
            vec![
                7.12658368e-08,
                -4.94975842e-12,
                -4.66292813e-16,
                -1.89606177e-19,
                0.0,
                0.0,
            ],
            vec![
                1.68211159e-13,
                -2.36004516e-16,
                4.30834149e-19,
                0.0,
                0.0,
                0.0,
            ],
            vec![3.43354661e-16, -5.89599185e-20, 0.0, 0.0, 0.0, 0.0],
            vec![-2.59342043e-19, 0.0, 0.0, 0.0, 0.0, 0.0],
        ],
        rot_x: vec![
            vec![0.0, -0.8660220003723347],
            vec![-0.5000058948363508, 0.0],
        ],
        rot_y: vec![
            vec![0.0, 0.5000058948363508],
            vec![-0.8660220003723347, 0.0],
        ],
        v2_ref: 1454.084,
        v3_ref: -1163.304,
        dva_scale_v2: 0.9999922183737754,
        dva_scale_v3: 0.9999922183737754,
        dva_shift_v2: 0.011315138187189011,
        dva_shift_v3: -0.009052396913596276,
        tp_affine: Some(TpAffineCorrection {
            det_to_optic_angles: [0.40391222222222223, 0.32314000000000004, 166.35746260968313],
            det_to_optic_order: "zyx".to_string(),
            optic_to_det_angles: [
                -166.35746260968313,
                -0.32314000000000004,
                -0.40391222222222223,
            ],
            optic_to_det_order: "xyz".to_string(),
            matrix: [
                [0.9999711809145235, 3.56397438181061e-05],
                [-3.9815786043908644e-05, 1.0000083422461237],
            ],
            translation: [-1.3001825367340704e-09, -2.926031446604081e-08],
        }),
        v23_to_sky_angles: vec![
            0.40391222222222223,
            0.32314000000000004,
            166.35746260968313,
            -69.49988098399622,
            -80.49914700081476,
        ],
        v23_to_sky_order: "zyxyz".to_string(),
    }));

    // Official STScI s_region polygon corners for r0101802001001001001_0001_wfi01_f146_cal.asdf
    let expected: [((f64, f64), (f64, f64)); 4] = [
        ((-0.5, -0.5), (80.280567940, -69.542591220)),
        ((-0.5, 4087.5), (80.617867418, -69.577245188)),
        ((4087.5, 4087.5), (80.718704816, -69.456833513)),
        ((4087.5, -0.5), (80.382846019, -69.423041435)),
    ];
    for &((cx, cy), (era, edec)) in &expected {
        let (ra, dec) = gwcs.pixel_to_sky(cx, cy);
        let d_arcsec = ((ra - era) * edec.to_radians().cos()).hypot(dec - edec) * 3600.0;
        assert!(
            d_arcsec < 0.0001,
            "corner ({cx},{cy}) error {d_arcsec}\" exceeds 0.1 mas: got ({ra},{dec}) vs ({era},{edec})"
        );
    }

    // Native Roman WFI pixel scale is ~0.109 arcsec/px -> ~2.8e-13 sr/px.
    let area = gwcs.pixel_area_sr();
    let scale_arcsec = area.sqrt().to_degrees() * 3600.0;
    assert!(
        (0.105..=0.115).contains(&scale_arcsec),
        "unexpected WFI pixel scale {scale_arcsec}\""
    );
}

#[test]
fn deepzoom_scratch_wraparound_stays_deterministic() {
    // Regression test for Astra P2 finding: alternating small/large tiles across >256
    // iterations (forcing u8 generation wraparound) must match a fresh Scratch buffer.
    let w_big = 96;
    let h_big = 96;
    let mut big_rgb = vec![12u8; w_big * h_big * 3];
    for &(cx, cy) in &[(20usize, 20usize), (48, 48), (74, 70)] {
        for dy in -2isize..=2 {
            for dx in -2isize..=2 {
                let d2 = (dx * dx + dy * dy) as f32;
                let v = (240.0 * (-d2 / 2.2).exp()) as u8;
                let idx = ((cy as isize + dy) as usize * w_big + (cx as isize + dx) as usize) * 3;
                big_rgb[idx] = big_rgb[idx].saturating_add(v);
                big_rgb[idx + 1] = big_rgb[idx + 1].saturating_add(v);
                big_rgb[idx + 2] = big_rgb[idx + 2].saturating_add(v);
            }
        }
    }
    let small_rgb = vec![12u8; 32 * 32 * 3];
    let big_bounds = TileBounds {
        w: w_big,
        h: h_big,
        trim_left: 0,
        trim_top: 0,
        content_w: w_big,
        content_h: h_big,
    };
    let small_bounds = TileBounds {
        w: 32,
        h: 32,
        trim_left: 0,
        trim_top: 0,
        content_w: 32,
        content_h: 32,
    };

    let mut fresh = Scratch::new();
    let expected = detect_stars_rgb(&big_rgb, big_bounds, Preset::BALANCED, &mut fresh);
    assert_eq!(expected.count, 3);

    let mut reused = Scratch::new();
    for iter in 0..520 {
        let _ = detect_stars_rgb(&small_rgb, small_bounds, Preset::BALANCED, &mut reused);
        let got = detect_stars_rgb(&big_rgb, big_bounds, Preset::BALANCED, &mut reused);
        assert_eq!(
            got.count, expected.count,
            "generation wraparound mismatch at iter {iter}"
        );
    }
}

#[test]
fn asdf_l2_applies_conversion_megajanskys_once() {
    use roman_star_analyzer::io::asdf::load_science_image;

    let path = std::env::temp_dir().join(format!("roman_l2_conv_{}.asdf", std::process::id()));
    let mut payload = Vec::new();
    for _ in 0..(8 * 8) {
        payload.extend_from_slice(&100.0f32.to_le_bytes());
    }
    let yaml = "\
#ASDF 1.0.0
%YAML 1.1
--- !core/asdf-1.1.0
roman: !<asdf://stsci.edu/datamodels/roman/tags/wfi_image-1.1.0>
  meta:
    instrument: {detector: WFI01, optical_element: F146}
    photometry: {conversion_megajanskys: 0.21521180868148804, conversion_megajanskys_uncertainty: 0.013,
      pixel_area: 2.802227579753319e-13}
  data: !core/ndarray-1.1.0
    source: 0
    datatype: float32
    byteorder: little
    shape: [8, 8]
...
";
    let mut bytes = yaml.as_bytes().to_vec();
    bytes.extend_from_slice(b"\xD3BLK");
    bytes.extend_from_slice(&48u16.to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(&[0u8; 4]);
    bytes.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    bytes.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    bytes.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    bytes.extend_from_slice(&[0u8; 16]);
    bytes.extend_from_slice(&payload);

    std::fs::write(&path, &bytes).unwrap();
    let img = load_science_image(&path).unwrap();
    let _ = std::fs::remove_file(&path);

    assert!(img.is_level2);
    assert_eq!(img.detector.as_deref(), Some("WFI01"));
    assert!((img.data[0] - 21.52118).abs() < 1e-3, "got {}", img.data[0]);
    assert!((img.effective_pixel_area_sr() - 2.802227579753319e-13).abs() < 1e-18);
}
