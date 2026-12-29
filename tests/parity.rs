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
    let wcs = AsdfWcs {
        crpix: [103299.5, 79299.5],
        crval: [266.53846153846155, -27.486426250381285],
        cdelt: [1.5277777777777777e-05, 1.5277777777777777e-05],
        pc: [[-1.0, 0.0], [0.0, 1.0]],
    };
    let (ra, dec) = wcs.pixel_to_sky(2499.5, 2499.5);
    assert!((ra - 268.29256).abs() < 0.01, "ra={ra}");
    assert!((dec - (-28.64830)).abs() < 0.01, "dec={dec}");
}
