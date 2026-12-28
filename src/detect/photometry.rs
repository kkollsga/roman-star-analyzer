use crate::stats::{LinearStar, TileResult};

/// Deterministic descending-strength non-maximum suppression (skipping radius-1
/// writes because adjacent candidates cannot both pass the tie-broken 3×3 test)
/// plus local 4-pixel-offset sky-subtracted RGB color classification.
#[allow(clippy::too_many_arguments)]
pub fn nms_and_classify_rgb(
    rgb: &[u8],
    smooth: &[f32],
    diff: &[f32],
    w: usize,
    h: usize,
    candidates: &[u64],
    claimed: &mut [u8],
    generation: u8,
) -> TileResult {
    let mut res = TileResult::default();

    for &key in candidates {
        let idx = key as u32 as usize;
        if claimed[idx] == generation {
            continue;
        }
        let y = idx / w;
        let x = idx - y * w;
        let s_val = smooth[idx];
        let d_val = diff[idx];

        if s_val >= 218.0 {
            let sup_r: usize = if s_val >= 244.0 { 6 } else { 3 };
            let sy0 = y.saturating_sub(sup_r);
            let sy1 = (y + sup_r).min(h - 1);
            let sx0 = x.saturating_sub(sup_r);
            let sx1 = (x + sup_r).min(w - 1);
            let r2 = (sup_r * sup_r + 1) as isize;
            let xi = x as isize;
            let yi = y as isize;

            for sy in sy0..=sy1 {
                let dy = sy as isize - yi;
                let s_row = sy * w;
                for sx in sx0..=sx1 {
                    let dx = sx as isize - xi;
                    if dx * dx + dy * dy <= r2 {
                        claimed[s_row + sx] = generation;
                    }
                }
            }
        }

        res.count += 1;
        if s_val >= 175.0 || d_val >= 65.0 {
            res.bright += 1;
        }

        let rx_l = x.saturating_sub(4);
        let rx_r = if x + 4 < w { x + 4 } else { w - 1 };
        let ry_u = y.saturating_sub(4);
        let ry_d = if y + 4 < h { y + 4 } else { h - 1 };

        let p_c = idx * 3;
        let p_l = (y * w + rx_l) * 3;
        let p_r = (y * w + rx_r) * 3;
        let p_u = (ry_u * w + x) * 3;
        let p_d = (ry_d * w + x) * 3;

        let bg_r =
            0.25 * (rgb[p_l] as f32 + rgb[p_r] as f32 + rgb[p_u] as f32 + rgb[p_d] as f32);
        let bg_g = 0.25
            * (rgb[p_l + 1] as f32
                + rgb[p_r + 1] as f32
                + rgb[p_u + 1] as f32
                + rgb[p_d + 1] as f32);
        let bg_b = 0.25
            * (rgb[p_l + 2] as f32
                + rgb[p_r + 2] as f32
                + rgb[p_u + 2] as f32
                + rgb[p_d + 2] as f32);

        let dr = (rgb[p_c] as f32 - bg_r).max(0.0);
        let dg = (rgb[p_c + 1] as f32 - bg_g).max(0.0);
        let db = (rgb[p_c + 2] as f32 - bg_b).max(0.0);
        let sum_rgb = dr + dg + db;

        if sum_rgb > 3.0 {
            let diff_rb = (dr - db) / sum_rgb;
            if diff_rb < -0.07 {
                res.blue += 1;
            } else if diff_rb > 0.22 {
                res.red += 1;
            } else if diff_rb > 0.075 {
                res.warm += 1;
            } else {
                res.white += 1;
            }
        } else {
            res.white += 1;
        }
    }

    res
}

/// Linear float32 star detector & circular-aperture photometer for calibrated
/// Roman WFI L2/L3 ASDF science frames.
///
/// Handles NaN / Inf masked pixels cleanly, estimates local sky background in
/// 64×64 cells via median + negative-half MAD sigma, finds 3×3 local peaks
/// above `k_sigma * sigma`, rejects 4-axis cosmic-ray/diffraction ridges,
/// and integrates background-subtracted flux inside an `r = 3 px` aperture.
pub fn detect_stars_linear_impl(
    flux: &[f32],
    w: usize,
    h: usize,
    k_sigma: f32,
    ridge_ratio: f32,
) -> (Vec<LinearStar>, usize) {
    if w < 7 || h < 7 || flux.len() < w * h {
        return (Vec::new(), 0);
    }

    let n = w * h;
    let mut valid_pixels = 0usize;
    let mut clean = vec![0.0f32; n];
    let mut valid = vec![0u8; n];
    for i in 0..n {
        let v = flux[i];
        if v.is_finite() {
            clean[i] = v;
            valid[i] = 1;
            valid_pixels += 1;
        }
    }
    if valid_pixels < 64 {
        return (Vec::new(), valid_pixels);
    }

    // 3x3 matched-filter smoothing on valid pixels.
    let mut smooth = vec![0.0f32; n];
    for y in 1..h - 1 {
        let row = y * w;
        for x in 1..w - 1 {
            let idx = row + x;
            if valid[idx] == 0 {
                continue;
            }
            let s = (clean[idx - w - 1] + 2.0 * clean[idx - w] + clean[idx - w + 1]
                + 2.0 * clean[idx - 1] + 4.0 * clean[idx] + 2.0 * clean[idx + 1]
                + clean[idx + w - 1] + 2.0 * clean[idx + w] + clean[idx + w + 1])
                * 0.0625;
            smooth[idx] = s;
        }
    }

    // Cell-wise sky background (median) & robust noise floor (negative-half MAD -> sigma).
    let grid_cols = w.div_ceil(64);
    let grid_rows = h.div_ceil(64);
    let mut cell_bg = vec![0.0f32; grid_cols * grid_rows];
    let mut cell_sigma = vec![0.0f32; grid_cols * grid_rows];
    let mut scratch_vals = Vec::with_capacity(4096);

    for gy in 0..grid_rows {
        let cy0 = gy * 64;
        let cy1 = (cy0 + 64).min(h);
        for gx in 0..grid_cols {
            let cx0 = gx * 64;
            let cx1 = (cx0 + 64).min(w);
            scratch_vals.clear();
            for y in cy0..cy1 {
                let off = y * w;
                for x in cx0..cx1 {
                    if valid[off + x] != 0 {
                        scratch_vals.push(smooth[off + x]);
                    }
                }
            }
            let cidx = gy * grid_cols + gx;
            if scratch_vals.len() < 16 {
                cell_bg[cidx] = 0.0;
                cell_sigma[cidx] = f32::INFINITY;
                continue;
            }
            let mid = scratch_vals.len() / 2;
            let (_, median_ref, _) =
                scratch_vals.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
            let bg = *median_ref;
            cell_bg[cidx] = bg;

            let mut neg_sq = 0.0f64;
            let mut neg_cnt = 0usize;
            for &v in &scratch_vals {
                let d = v - bg;
                if d < 0.0 {
                    neg_sq += (d as f64) * (d as f64);
                    neg_cnt += 1;
                }
            }
            let sigma = if neg_cnt >= 8 {
                (neg_sq / neg_cnt as f64).sqrt() as f32
            } else {
                f32::INFINITY
            };
            cell_sigma[cidx] = sigma.max(1e-7);
        }
    }

    let mut stars = Vec::new();
    for y in 3..h - 3 {
        let row = y * w;
        let gy = y >> 6;
        for x in 3..w - 3 {
            let idx = row + x;
            if valid[idx] == 0 {
                continue;
            }
            let cidx = gy * grid_cols + (x >> 6);
            let sigma = cell_sigma[cidx];
            if !sigma.is_finite() {
                continue;
            }
            let bg = cell_bg[cidx];
            let v = smooth[idx];
            let net = v - bg;
            if net < k_sigma * sigma {
                continue;
            }

            // Tie-broken 3x3 local maximum.
            if v <= smooth[idx - w - 1]
                || v <= smooth[idx - w]
                || v <= smooth[idx - w + 1]
                || v <= smooth[idx - 1]
                || v < smooth[idx + 1]
                || v < smooth[idx + w - 1]
                || v < smooth[idx + w]
                || v < smooth[idx + w + 1]
            {
                continue;
            }

            // 4-axis ridge/spike rejection at +/- 2 px.
            let d_h = v - 0.5 * (smooth[idx - 2] + smooth[idx + 2]);
            let d_v = v - 0.5 * (smooth[idx - 2 * w] + smooth[idx + 2 * w]);
            let d_1 = v - 0.5 * (smooth[idx - 2 * w - 2] + smooth[idx + 2 * w + 2]);
            let d_2 = v - 0.5 * (smooth[idx - 2 * w + 2] + smooth[idx + 2 * w - 2]);
            let max_drop = d_h.max(d_v).max(d_1).max(d_2);
            if max_drop <= 0.0 {
                continue;
            }
            let mut drops = [d_h, d_v, d_1, d_2];
            drops.sort_by(|a, b| a.total_cmp(b));
            if drops[1] < max_drop * ridge_ratio {
                continue;
            }

            // Circular aperture photometry (r = 3 px) on unsmoothed linear flux.
            let mut ap_flux = 0.0f32;
            for dy in -3isize..=3 {
                let sy = (y as isize + dy) as usize;
                let s_row = sy * w;
                for dx in -3isize..=3 {
                    if dx * dx + dy * dy <= 9 {
                        let sx = (x as isize + dx) as usize;
                        if valid[s_row + sx] != 0 {
                            ap_flux += clean[s_row + sx] - bg;
                        }
                    }
                }
            }

            stars.push(LinearStar {
                x,
                y,
                peak_flux: clean[idx],
                background: bg,
                net_flux: net,
                snr: net / sigma,
                aperture_flux: ap_flux,
            });
        }
    }

    stars.sort_unstable_by(|a, b| b.snr.total_cmp(&a.snr));
    (stars, valid_pixels)
}
