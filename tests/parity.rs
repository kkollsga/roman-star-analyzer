use roman_star_analyzer::config::{Preset, TileBounds};
use roman_star_analyzer::detect::peaks::sort_u64_radix_64;
use roman_star_analyzer::detect::{detect_stars_linear, detect_stars_rgb, Scratch};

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

    // Blue, white, warm, and red Gaussian stars well-separated.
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

    // Full-span horizontal bright ridge (diffraction spike across the tile, no artificial endpoints).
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
fn detects_stars_in_linear_f32_with_nans() {
    let w = 128;
    let h = 128;
    let mut flux = vec![1.5f32; w * h];

    // Add deterministic low-level background noise.
    for (i, px) in flux.iter_mut().enumerate() {
        let n = ((i.wrapping_mul(1103515245).wrapping_add(12345) >> 16) & 0xFF) as f32 / 255.0;
        *px += (n - 0.5) * 0.2;
    }

    // Add a NaN masked detector border.
    for y in 0..h {
        flux[y * w] = f32::NAN;
    }

    // Inject two clean point sources.
    for (cx, cy, amp) in [(40.0f32, 50.0f32, 25.0f32), (88.0f32, 74.0f32, 12.0f32)] {
        for y in 0..h {
            for x in 0..w {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                flux[y * w + x] += amp * (-(dx * dx + dy * dy) / 3.0).exp();
            }
        }
    }

    let (stars, valid) = detect_stars_linear(&flux, w, h, 5.0, 0.15);
    assert_eq!(valid, w * h - h);
    assert_eq!(stars.len(), 2);
    assert!(stars[0].snr > stars[1].snr);
    assert!(stars[0].aperture_flux > 0.0);
}
