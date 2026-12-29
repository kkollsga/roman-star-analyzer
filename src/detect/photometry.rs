use crate::stats::{DetectedStarDot, TileResult, WorkerAgg};

/// Deterministic descending-strength non-maximum suppression (skipping radius-1
/// writes because adjacent candidates cannot both pass the tie-broken 3×3 test)
/// plus local 4-pixel-offset sky-subtracted RGB color classification and
/// optional luminosity / 2D Color–Magnitude Diagram (CMD) histogram accumulation.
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
    mut agg: Option<&mut WorkerAgg>,
    mut top_dots: Option<(&mut Vec<DetectedStarDot>, usize)>,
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

        let bg_r = 0.25 * (rgb[p_l] as f32 + rgb[p_r] as f32 + rgb[p_u] as f32 + rgb[p_d] as f32);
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

        let (diff_rb, color_code) = if sum_rgb > 3.0 {
            let ci = (dr - db) / sum_rgb;
            let code = if ci < -0.07 {
                res.blue += 1;
                0u8
            } else if ci > 0.22 {
                res.red += 1;
                3u8
            } else if ci > 0.075 {
                res.warm += 1;
                2u8
            } else {
                res.white += 1;
                1u8
            };
            (ci, code)
        } else {
            res.white += 1;
            (0.0, 1u8)
        };

        if let Some((dots, max_dots)) = top_dots.as_mut() {
            if dots.len() < *max_dots {
                dots.push(DetectedStarDot {
                    x: x as u16,
                    y: y as u16,
                    strength: s_val + d_val,
                    color: color_code,
                });
            }
        }

        if let Some(a) = agg.as_deref_mut() {
            let l_bin = ((s_val.clamp(0.0, 255.9) as usize) >> 4).min(15);
            a.peak_luminance_hist[l_bin] += 1;

            // Map color index [-0.6, +0.6] into 12 bins (and 8 bins for the 8x8 CMD grid).
            let norm_c = ((diff_rb + 0.6) / 1.2).clamp(0.0, 0.9999);
            let c12 = (norm_c * 12.0) as usize;
            a.color_index_hist[c12] += 1;

            let b8 = (l_bin >> 1).min(7);
            let c8 = (norm_c * 8.0) as usize;
            a.cmd_grid_8x8[b8][c8] += 1;
        }
    }

    res
}
