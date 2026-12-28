use crate::config::Preset;
use crate::detect::MAX_CANDIDATES;

/// Computes adaptive negative-half RMS noise floor per 64×64 cell and precomputes
/// `max(min_delta, k_sigma * clamp(sigma, 2.2, 26.0))`.
pub fn compute_cell_thresholds(
    diff: &[f32],
    w: usize,
    h: usize,
    grid_cols: usize,
    grid_rows: usize,
    preset: Preset,
    cell_threshold: &mut [f32],
) {
    for gy in 0..grid_rows {
        let cy0 = gy * 64;
        let cy1 = (cy0 + 64).min(h);
        for gx in 0..grid_cols {
            let cx0 = gx * 64;
            let cx1 = (cx0 + 64).min(w);
            let mut sum_neg_sq = 0.0f64;
            let mut count_neg = 0usize;
            for y in cy0..cy1 {
                let row = &diff[y * w + cx0..y * w + cx1];
                for &d in row {
                    let neg = d < -0.001;
                    let df = if neg { d as f64 } else { 0.0 };
                    sum_neg_sq += df * df;
                    count_neg += neg as usize;
                }
            }
            let raw_sigma = if count_neg >= 16 {
                (sum_neg_sq / count_neg as f64).sqrt() as f32
            } else {
                2.5
            };
            cell_threshold[gy * grid_cols + gx] = preset
                .min_delta
                .max(preset.k_sigma * raw_sigma.clamp(2.2, 26.0));
        }
    }
}

/// Builds a 64-bit raster-order local-peak bitmask for one cell scanline `[start..end)`.
/// Earlier neighbors (`y-1`, `x-1`) must be strictly smaller; later neighbors may tie.
#[inline]
pub fn peak_mask_scanline(
    diff: &[f32],
    w: usize,
    y: usize,
    start: usize,
    end: usize,
    threshold: f32,
) -> u64 {
    assert!(start <= end && end <= w && end - start <= 64 && y < diff.len() / w);
    let row = y * w;
    let mut mask = 0u64;
    let mut x = start;

    #[cfg(target_arch = "aarch64")]
    if y > 0 && row + 2 * w <= diff.len() && x > 0 && end < w {
        // SAFETY: `y > 0`, `row + 2 * w <= diff.len()`, `x > 0`, and `end < w`
        // guarantee all three rows and 1-pixel horizontal halos are in bounds.
        unsafe {
            use std::arch::aarch64::*;
            let bits = [1u32, 2, 4, 8];
            let weights = vld1q_u32(bits.as_ptr());
            let v_thresh = vdupq_n_f32(threshold);
            while x + 4 <= end {
                let p = diff.as_ptr().add(row + x);
                let a = p.sub(w);
                let b = p.add(w);
                let v = vld1q_f32(p);
                let before = vmaxq_f32(
                    vmaxq_f32(vld1q_f32(a.sub(1)), vld1q_f32(a)),
                    vmaxq_f32(vld1q_f32(a.add(1)), vld1q_f32(p.sub(1))),
                );
                let after = vmaxq_f32(
                    vmaxq_f32(vld1q_f32(b.sub(1)), vld1q_f32(b)),
                    vmaxq_f32(vld1q_f32(b.add(1)), vld1q_f32(p.add(1))),
                );
                let keep = vandq_u32(
                    vcgtq_f32(v, before),
                    vcgeq_f32(v, vmaxq_f32(after, v_thresh)),
                );
                mask |= (vaddvq_u32(vandq_u32(keep, weights)) as u64) << (x - start);
                x += 4;
            }
        }
    }

    while x < end {
        let i = row + x;
        let v = diff[i];
        let left = x > 0;
        let right = x + 1 < w;
        if v >= threshold
            && !(y > 0
                && ((left && v <= diff[i - w - 1])
                    || v <= diff[i - w]
                    || (right && v <= diff[i - w + 1])))
            && !(left && v <= diff[i - 1])
            && !(right && v < diff[i + 1])
            && !(i + w < diff.len()
                && ((left && v < diff[i + w - 1])
                    || v < diff[i + w]
                    || (right && v < diff[i + w + 1])))
        {
            mask |= 1u64 << (x - start);
        }
        x += 1;
    }

    mask
}

/// Extracts candidate stars passing peak threshold, `min_peak`, and 4-axis ridge rejection,
/// packing deterministic sort keys `((!v.to_bits() as u64) << 32) | pixel_idx`.
#[allow(clippy::too_many_arguments)]
pub fn extract_candidates(
    diff: &[f32],
    smooth: &[f32],
    cell_threshold: &[f32],
    w: usize,
    h: usize,
    trim_left: usize,
    trim_top: usize,
    x_end: usize,
    y_end: usize,
    grid_cols: usize,
    preset: Preset,
    candidates: &mut Vec<u64>,
) {
    candidates.clear();
    let gx_start = trim_left / 64;
    let gx_end = x_end.div_ceil(64);

    for y in trim_top..y_end {
        let y_m2 = y.saturating_sub(2);
        let y_p2 = if y + 2 < h { y + 2 } else { h - 1 };
        let row_off = y * w;
        let row_m2 = y_m2 * w;
        let row_p2 = y_p2 * w;
        let gy_off = (y >> 6) * grid_cols;

        for gx in gx_start..gx_end {
            let start = trim_left.max(gx * 64);
            let end = x_end.min(gx * 64 + 64);
            let mut mask = peak_mask_scanline(diff, w, y, start, end, cell_threshold[gy_off + gx]);

            while mask != 0 {
                let x = start + mask.trailing_zeros() as usize;
                mask &= mask - 1;
                let idx = row_off + x;
                let s_val = smooth[idx];
                if s_val < preset.min_peak {
                    continue;
                }
                let v = diff[idx];

                if s_val < 236.0 {
                    let x_m2 = x.saturating_sub(2);
                    let x_p2 = if x + 2 < w { x + 2 } else { w - 1 };

                    let d_h = v - 0.5 * (diff[row_off + x_m2] + diff[row_off + x_p2]);
                    let d_v = v - 0.5 * (diff[row_m2 + x] + diff[row_p2 + x]);
                    let d_1 = v - 0.5 * (diff[row_m2 + x_m2] + diff[row_p2 + x_p2]);
                    let d_2 = v - 0.5 * (diff[row_m2 + x_p2] + diff[row_p2 + x_m2]);

                    let max_drop = d_h.max(d_v).max(d_1).max(d_2);
                    if max_drop <= 0.5 {
                        continue;
                    }

                    let (mut a, mut b, mut c, mut d) = (d_h, d_v, d_1, d_2);
                    if a > b {
                        std::mem::swap(&mut a, &mut b);
                    }
                    if c > d {
                        std::mem::swap(&mut c, &mut d);
                    }
                    if a > c {
                        std::mem::swap(&mut a, &mut c);
                    }
                    if b > d {
                        std::mem::swap(&mut b, &mut d);
                    }
                    let second_smallest = b.min(c);

                    if second_smallest < max_drop * preset.ridge_ratio {
                        continue;
                    }
                    if second_smallest < v * 0.08 {
                        continue;
                    }
                }

                if candidates.len() < MAX_CANDIDATES {
                    candidates.push(((!v.to_bits() as u64) << 32) | idx as u64);
                }
            }
        }
    }
}

/// 64-bucket MSD radix sort (`[u16; 64]` = 128 bytes in L1 cache) + insertion sort
/// on tiny buckets. Sorts packed descending-strength `u64` keys in linear time.
#[inline]
pub fn sort_u64_radix_64(keys: &mut [u64], tmp: &mut [u64]) {
    let n = keys.len();
    if n <= 1 {
        return;
    }
    if n <= 48 {
        for i in 1..n {
            let key = keys[i];
            let mut j = i;
            while j > 0 && key < keys[j - 1] {
                keys[j] = keys[j - 1];
                j -= 1;
            }
            keys[j] = key;
        }
        return;
    }

    // (!0x4380_0000) >> 20 = 3015 (256.0f32); (!0x4080_0000) >> 20 = 3063 (4.0f32).
    // Subtracting 3015 maps [256.0 .. 1.0] monotonically into [0..63].
    let mut counts = [0u16; 64];
    let mut offsets = [0u16; 64];

    for &k in keys.iter() {
        let b = (k >> 52).saturating_sub(3015).min(63) as usize;
        counts[b] += 1;
    }

    let mut acc = 0u16;
    for b in 0..64 {
        offsets[b] = acc;
        acc += counts[b];
    }

    for &k in keys.iter() {
        let b = (k >> 52).saturating_sub(3015).min(63) as usize;
        let dst = offsets[b] as usize;
        offsets[b] += 1;
        tmp[dst] = k;
    }

    let mut start = 0usize;
    for &cnt in &counts {
        let len = cnt as usize;
        if len == 0 {
            continue;
        }
        let end = start + len;
        keys[start] = tmp[start];
        if len > 1 {
            for (i, &key) in tmp.iter().enumerate().take(end).skip(start + 1) {
                let mut j = i;
                while j > start && key < keys[j - 1] {
                    keys[j] = keys[j - 1];
                    j -= 1;
                }
                keys[j] = key;
            }
        }
        start = end;
    }
}
