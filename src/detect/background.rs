/// SIMD-friendly 11-tap (`r = 5`) horizontal box blur in `f64` precision.
///
/// Replaces the serial sliding-sum loop-carried dependency chain with a two-pass
/// pair-sum (`p2`) + tree reduction directly over `f32` source rows, allowing LLVM
/// to auto-vectorize cleanly to 4-pipe `f64x2` NEON (`fcvtl`/`fadd.2d`/`fmul.2d`/`fcvtn`)
/// with zero edge-clamp loops and zero loop-carried stalls.
#[inline]
fn horiz_box_r5_simd(src: &[f32], dst: &mut [f32], p2: &mut [f64]) {
    let w = src.len();
    assert!(w >= 12 && dst.len() >= w && p2.len() >= w + 9);

    let f0 = src[0] as f64;
    let f0_2 = f0 + f0;
    p2[0] = f0_2;
    p2[1] = f0_2;
    p2[2] = f0_2;
    p2[3] = f0_2;
    p2[4] = f0_2;

    let n_pair = w - 1;
    let s_a = &src[..n_pair];
    let s_b = &src[1..w];
    let p2_mid = &mut p2[5..5 + n_pair];
    for i in 0..n_pair {
        p2_mid[i] = s_a[i] as f64 + s_b[i] as f64;
    }

    let fl = src[w - 1] as f64;
    let fl_2 = fl + fl;
    p2[4 + w] = fl_2;
    p2[5 + w] = fl_2;
    p2[6 + w] = fl_2;
    p2[7 + w] = fl_2;
    p2[8 + w] = fl_2;

    const INV: f64 = 1.0 / 11.0;
    let n_main = w - 5;
    let p0 = &p2[0..n_main];
    let p2s = &p2[2..2 + n_main];
    let p4 = &p2[4..4 + n_main];
    let p6 = &p2[6..6 + n_main];
    let p8 = &p2[8..8 + n_main];
    let s5 = &src[5..w];
    let d_main = &mut dst[..n_main];

    for i in 0..n_main {
        let sum = ((p0[i] + p2s[i]) + (p4[i] + p6[i])) + (p8[i] + s5[i] as f64);
        d_main[i] = (sum * INV) as f32;
    }

    for i in n_main..w {
        let sum = ((p2[i] + p2[i + 2]) + (p2[i + 4] + p2[i + 6])) + (p2[i + 8] + fl);
        dst[i] = (sum * INV) as f32;
    }
}

/// General-radius fallback for tiny mosaic-edge tiles (`w < 12` or `r != 5`).
#[inline]
fn horiz_box_general(src: &[f32], dst: &mut [f32], r: usize, inv: f64) {
    let w = src.len();
    let s0 = src[0] as f64;
    let mut sum = s0 * (r + 1) as f64;
    for k in 1..=r {
        sum += src[k.min(w - 1)] as f64;
    }
    dst[0] = (sum * inv) as f32;

    let left_end = (r + 1).min(w);
    for x in 1..left_end {
        sum += src[(x + r).min(w - 1)] as f64 - s0;
        dst[x] = (sum * inv) as f32;
    }
    let mid_end = w.saturating_sub(r).max(left_end);
    for x in left_end..mid_end {
        sum += src[x + r] as f64 - src[x - r - 1] as f64;
        dst[x] = (sum * inv) as f32;
    }
    let sl = src[w - 1] as f64;
    for x in mid_end..w {
        sum += sl - src[x.saturating_sub(r + 1)] as f64;
        dst[x] = (sum * inv) as f32;
    }
}

/// Streaming 16-row ring background estimator.
///
/// - When `CLIP == true` (pass 1): blurs `smooth` and writes `min(smooth, bg + 18.0)` into `work`.
/// - When `CLIP == false` (pass 2): blurs clipped `work` in-place via the ring and writes
///   the background-subtracted residual `smooth - bg` into `work`.
#[allow(clippy::too_many_arguments)]
pub fn background_pass<const CLIP: bool>(
    smooth: &[f32],
    work: &mut [f32],
    rows: &mut [f32],
    p2: &mut [f64],
    sums: &mut [f64],
    w: usize,
    h: usize,
    r: usize,
) {
    assert!(
        w >= 3
            && h >= 3
            && smooth.len() >= w * h
            && work.len() >= w * h
            && rows.len() >= 16 * w
            && p2.len() >= w + 9
            && sums.len() >= w
    );

    let inv = 1.0 / (2 * r + 1) as f64;
    let rp1 = (r + 1) as f64;
    let fast_r5 = r == 5 && w >= 12;
    let sums = &mut sums[..w];
    let mut next = 0usize;

    for y in 0..h {
        let add_y = (y + r).min(h - 1);
        while next <= add_y {
            let s_off = next * w;
            let d_off = (next & 15) * w;
            let src_row = if CLIP {
                &smooth[s_off..s_off + w]
            } else {
                &work[s_off..s_off + w]
            };
            let dst_row = &mut rows[d_off..d_off + w];
            if fast_r5 {
                horiz_box_r5_simd(src_row, dst_row, p2);
            } else {
                horiz_box_general(src_row, dst_row, r, inv);
            }
            next += 1;
        }

        if y == 0 {
            let r0 = &rows[..w];
            for x in 0..w {
                sums[x] = r0[x] as f64 * rp1;
            }
            for k in 1..=r {
                let kk = k.min(h - 1);
                let rk = &rows[(kk & 15) * w..(kk & 15) * w + w];
                for x in 0..w {
                    sums[x] += rk[x] as f64;
                }
            }
        } else {
            let sub_y = y.saturating_sub(r + 1);
            let a = &rows[(add_y & 15) * w..(add_y & 15) * w + w];
            let b = &rows[(sub_y & 15) * w..(sub_y & 15) * w + w];
            for x in 0..w {
                sums[x] += a[x] as f64 - b[x] as f64;
            }
        }

        let s_row = &smooth[y * w..y * w + w];
        let out_row = &mut work[y * w..y * w + w];
        for x in 0..w {
            let bg = (sums[x] * inv) as f32;
            out_row[x] = if CLIP {
                let cap = bg + 18.0;
                if s_row[x] < cap {
                    s_row[x]
                } else {
                    cap
                }
            } else {
                s_row[x] - bg
            };
        }
    }
}
