pub mod background;
pub mod peaks;
pub mod photometry;
pub mod psf;
pub mod psf_photometry;

use crate::config::{Preset, TileBounds};
use crate::io::asdf::AsdfWcs;
use crate::stats::{DetectedStarDot, TileResult, WorkerAgg};
pub use psf_photometry::{
    detect_and_measure_linear, run_completeness_test, LinearDetectConfig, LinearDetectionOutput,
};

pub const MAX_CANDIDATES: usize = 8192;

/// Reusable per-worker scratch buffers so tile processing performs zero
/// heap allocations in the hot loop.
pub struct Scratch {
    pub lum: Vec<f32>,
    pub psf: Vec<f32>,
    pub smooth: Vec<f32>,
    pub rows: Vec<f32>,
    pub p2: Vec<f64>,
    pub sums: Vec<f64>,
    pub diff: Vec<f32>,
    pub claimed: Vec<u8>,
    pub generation: u8,
    pub cell_threshold: Vec<f32>,
    pub candidates: Vec<u64>,
    pub cand_tmp: Vec<u64>,
}

impl Default for Scratch {
    fn default() -> Self {
        Self::new()
    }
}

impl Scratch {
    pub fn new() -> Self {
        let cap = 264 * 264;
        Self {
            lum: vec![0.0; 320],
            psf: vec![0.0; 3 * 320],
            smooth: vec![0.0; cap],
            rows: vec![0.0; 16 * 320],
            p2: vec![0.0; 336],
            sums: vec![0.0; 320],
            diff: vec![0.0; cap],
            claimed: vec![0; cap],
            generation: 0,
            cell_threshold: vec![0.0; 64],
            candidates: Vec::with_capacity(MAX_CANDIDATES),
            cand_tmp: vec![0; MAX_CANDIDATES],
        }
    }

    pub fn ensure(&mut self, w: usize, h: usize) {
        if w > self.lum.len() {
            self.lum.resize(w, 0.0);
            self.psf.resize(3 * w, 0.0);
            self.rows.resize(16 * w, 0.0);
            self.p2.resize(w + 16, 0.0);
            self.sums.resize(w, 0.0);
        }
        let n_pixels = w * h;
        if n_pixels > self.smooth.len() {
            self.smooth.resize(n_pixels, 0.0);
            self.diff.resize(n_pixels, 0.0);
            self.claimed.resize(n_pixels, 0);
            self.claimed.fill(0);
            self.generation = 0;
        }
        let need_cells = w.div_ceil(64) * h.div_ceil(64);
        if need_cells > self.cell_threshold.len() {
            self.cell_threshold.resize(need_cells, 0.0);
        }
    }
}

/// Detects, filters, and color-classifies stars inside an 8-bit RGB tile,
/// optionally accumulating luminosity & 2D Color–Magnitude histograms into `agg`
/// and/or capturing the `max_dots` brightest star positions.
pub fn detect_stars_rgb_full(
    rgb: &[u8],
    bounds: TileBounds,
    preset: Preset,
    sc: &mut Scratch,
    agg: Option<&mut WorkerAgg>,
    top_dots: Option<(&mut Vec<DetectedStarDot>, usize)>,
) -> TileResult {
    let TileBounds {
        w,
        h,
        trim_left,
        trim_top,
        content_w,
        content_h,
    } = bounds;
    let n_pixels = w * h;
    if w < 3 || h < 3 || content_w == 0 || content_h == 0 || rgb.len() < n_pixels * 3 {
        return TileResult::default();
    }
    sc.ensure(w, h);

    let x_end = (trim_left + content_w).min(w);
    let y_end = (trim_top + content_h).min(h);

    let non_black = psf::stream_psf_rgb(
        rgb,
        w,
        h,
        trim_left,
        trim_top,
        x_end,
        y_end,
        &mut sc.lum[..w],
        &mut sc.psf[..3 * w],
        &mut sc.smooth[..n_pixels],
    );
    if non_black < 4 {
        return TileResult::default();
    }

    let r = (w.min(h) / 3).clamp(1, 5);
    background::background_pass::<true>(
        &sc.smooth[..n_pixels],
        &mut sc.diff[..n_pixels],
        &mut sc.rows[..16 * w],
        &mut sc.p2[..w + 9],
        &mut sc.sums[..w],
        w,
        h,
        r,
    );
    background::background_pass::<false>(
        &sc.smooth[..n_pixels],
        &mut sc.diff[..n_pixels],
        &mut sc.rows[..16 * w],
        &mut sc.p2[..w + 9],
        &mut sc.sums[..w],
        w,
        h,
        r,
    );

    let grid_cols = w.div_ceil(64);
    let grid_rows = h.div_ceil(64);
    let need_cells = grid_cols * grid_rows;

    peaks::compute_cell_thresholds(
        &sc.diff[..n_pixels],
        w,
        h,
        grid_cols,
        grid_rows,
        preset,
        &mut sc.cell_threshold[..need_cells],
    );

    peaks::extract_candidates(
        &sc.diff[..n_pixels],
        &sc.smooth[..n_pixels],
        &sc.cell_threshold[..need_cells],
        w,
        h,
        trim_left,
        trim_top,
        x_end,
        y_end,
        grid_cols,
        preset,
        &mut sc.candidates,
    );

    if sc.candidates.is_empty() {
        return TileResult::default();
    }

    peaks::sort_u64_radix_64(&mut sc.candidates, &mut sc.cand_tmp);

    sc.generation = sc.generation.wrapping_add(1);
    if sc.generation == 0 {
        sc.claimed.fill(0);
        sc.generation = 1;
    }

    photometry::nms_and_classify_rgb(
        rgb,
        &sc.smooth[..n_pixels],
        &sc.diff[..n_pixels],
        w,
        h,
        &sc.candidates,
        &mut sc.claimed[..n_pixels],
        sc.generation,
        agg,
        top_dots,
    )
}

/// Detects, filters, and color-classifies stars inside an 8-bit RGB tile,
/// optionally accumulating luminosity & 2D Color–Magnitude histograms into `agg`.
pub fn detect_stars_rgb_with_analytics(
    rgb: &[u8],
    bounds: TileBounds,
    preset: Preset,
    sc: &mut Scratch,
    agg: Option<&mut WorkerAgg>,
) -> TileResult {
    detect_stars_rgb_full(rgb, bounds, preset, sc, agg, None)
}

/// Detects, filters, and color-classifies stars inside an 8-bit RGB tile.
pub fn detect_stars_rgb(
    rgb: &[u8],
    bounds: TileBounds,
    preset: Preset,
    sc: &mut Scratch,
) -> TileResult {
    detect_stars_rgb_full(rgb, bounds, preset, sc, None, None)
}

/// Convenience wrapper for calibrated linear float32 star detection & PSF photometry.
pub fn detect_stars_linear(
    flux: &[f32],
    err: Option<&[f32]>,
    weight: Option<&[f32]>,
    wcs: Option<&AsdfWcs>,
    w: usize,
    h: usize,
    cfg: LinearDetectConfig,
) -> LinearDetectionOutput {
    detect_and_measure_linear(flux, err, weight, wcs, w, h, cfg)
}
