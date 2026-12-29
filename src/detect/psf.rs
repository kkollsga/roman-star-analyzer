/// Computes perceptual star luminance `0.24*R + 0.36*G + 0.20*B + 0.20*max(R,G,B)`
/// for one RGB scanline. Uses ARM64 NEON `vld3q_u8` + `vmaxq_u8` on aarch64.
#[inline]
pub fn luminance_row(rgb: &[u8], lum: &mut [f32]) {
    assert_eq!(rgb.len(), 3 * lum.len());
    #[cfg(target_arch = "aarch64")]
    let mut i = 0usize;
    #[cfg(not(target_arch = "aarch64"))]
    let i = 0usize;

    #[cfg(target_arch = "aarch64")]
    // SAFETY: `rgb.len() == 3 * lum.len()`, so `i + 16 <= lum.len()` guarantees
    // `3 * i + 48 <= rgb.len()` and `i + 16 <= lum.len()`.
    unsafe {
        use std::arch::aarch64::*;
        while i + 16 <= lum.len() {
            let p = vld3q_u8(rgb.as_ptr().add(3 * i));
            let mx = vmaxq_u8(p.0, vmaxq_u8(p.1, p.2));
            for (offset, r, g, b, m) in [
                (
                    0,
                    vget_low_u8(p.0),
                    vget_low_u8(p.1),
                    vget_low_u8(p.2),
                    vget_low_u8(mx),
                ),
                (
                    8,
                    vget_high_u8(p.0),
                    vget_high_u8(p.1),
                    vget_high_u8(p.2),
                    vget_high_u8(mx),
                ),
            ] {
                let (r, g, b, m) = (vmovl_u8(r), vmovl_u8(g), vmovl_u8(b), vmovl_u8(m));
                for (j, r, g, b, m) in [
                    (
                        0,
                        vget_low_u16(r),
                        vget_low_u16(g),
                        vget_low_u16(b),
                        vget_low_u16(m),
                    ),
                    (
                        4,
                        vget_high_u16(r),
                        vget_high_u16(g),
                        vget_high_u16(b),
                        vget_high_u16(m),
                    ),
                ] {
                    let scale = |v, c| vmulq_n_f32(vcvtq_f32_u32(vmovl_u16(v)), c);
                    let rg = vaddq_f32(scale(r, 0.24), scale(g, 0.36));
                    let l = vaddq_f32(vaddq_f32(rg, scale(b, 0.20)), scale(m, 0.20));
                    vst1q_f32(lum.as_mut_ptr().add(i + offset + j), l);
                }
            }
            i += 16;
        }
    }

    for (l, p) in lum[i..].iter_mut().zip(rgb[i * 3..].as_chunks::<3>().0) {
        let ru = p[0];
        let gu = p[1];
        let bu = p[2];
        let mc = ru.max(gu).max(bu) as f32;
        *l = 0.24 * (ru as f32) + 0.36 * (gu as f32) + 0.20 * (bu as f32) + 0.20 * mc;
    }
}

/// Streams RGB -> 1-row luminance -> 3-row rotating `[1, 2, 1]` separable PSF ring -> `smooth`.
///
/// The `0.25` factor from the horizontal pass and the `0.25` factor from the vertical pass
/// are fused into a single `0.0625` (`2^-4`) power-of-two multiply in the vertical pass,
/// which is IEEE-754 bit-for-bit identical for normal floats and saves 1 multiply/pixel.
#[allow(clippy::too_many_arguments)]
pub fn stream_psf_rgb(
    rgb: &[u8],
    w: usize,
    h: usize,
    trim_left: usize,
    trim_top: usize,
    x_end: usize,
    y_end: usize,
    lum: &mut [f32],
    psf: &mut [f32],
    smooth: &mut [f32],
) -> usize {
    assert!(w >= 3 && h >= 3);
    assert!(
        rgb.len() >= w * h * 3 && lum.len() >= w && psf.len() >= 3 * w && smooth.len() >= w * h
    );

    let mut non_black = 0usize;
    let mut slot_a = w;
    let mut slot_b = 2 * w;
    let mut slot_c = 0usize;

    for y in 0..h {
        luminance_row(&rgb[y * w * 3..][..w * 3], &mut lum[..w]);

        if non_black < 4 && y >= trim_top && y < y_end {
            for &v in &lum[trim_left..x_end] {
                if v > 3.5 {
                    non_black += 1;
                    if non_black == 4 {
                        break;
                    }
                }
            }
        }

        // Unscaled horizontal [1, 2, 1] pass (factor 0.25 deferred to vertical pass).
        {
            let dst = &mut psf[slot_c..slot_c + w];
            dst[0] = lum[0] * 3.0 + lum[1];
            let l0 = &lum[..w - 2];
            let l1 = &lum[1..w - 1];
            let l2 = &lum[2..w];
            let d_mid = &mut dst[1..w - 1];
            for i in 0..d_mid.len() {
                d_mid[i] = l0[i] + l1[i] * 2.0 + l2[i];
            }
            dst[w - 1] = lum[w - 2] + lum[w - 1] * 3.0;
        }

        if y > 0 {
            let a = &psf[slot_a..slot_a + w];
            let b = &psf[slot_b..slot_b + w];
            let c = &psf[slot_c..slot_c + w];
            let out = &mut smooth[(y - 1) * w..(y - 1) * w + w];

            if y == 1 {
                for x in 0..w {
                    out[x] = (b[x] * 3.0 + c[x]) * 0.0625;
                }
            } else {
                for x in 0..w {
                    out[x] = (a[x] + b[x] * 2.0 + c[x]) * 0.0625;
                }
            }

            if y == h - 1 {
                let last_out = &mut smooth[y * w..y * w + w];
                for x in 0..w {
                    last_out[x] = (b[x] + c[x] * 3.0) * 0.0625;
                }
            }
        }

        let prev_a = slot_a;
        slot_a = slot_b;
        slot_b = slot_c;
        slot_c = prev_a;
    }

    non_black
}
