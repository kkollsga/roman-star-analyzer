use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

/// Per-tile star census & spectral color classification.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TileResult {
    pub count: u64,
    pub bright: u64,
    pub blue: u64,
    pub white: u64,
    pub warm: u64,
    pub red: u64,
}

/// Brightest detected star inside a single DeepZoom tile (used for real-time visualization).
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct DetectedStarDot {
    pub x: u16,
    pub y: u16,
    pub strength: f32,
    /// `0 = blue`, `1 = white`, `2 = warm`, `3 = red`
    pub color: u8,
}

/// Normalized star dot inside the full Milky Way panorama (`u, v` in `[0.0, 1.0]`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct MacroStarDot {
    pub u: f32,
    pub v: f32,
    /// Normalized visual prominence in `[0.0, 1.0]`
    pub r: f32,
    /// `0 = blue`, `1 = white`, `2 = warm`, `3 = red`
    pub c: u8,
}

/// Completed visual macro-tile record streamed in real time and saved for instant replay.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacroTileCell {
    pub gx: usize,
    pub gy: usize,
    pub index: usize,
    pub total_cells: usize,
    pub l17_tiles: u64,
    pub stars: u64,
    pub bright: u64,
    pub colors: [u64; 4],
    pub sample_col: usize,
    pub sample_row: usize,
    pub top_stars: Vec<MacroStarDot>,
}

/// Full pre-saved or live-completed macro-grid Milky Way scan.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacroGridScan {
    pub mosaic: String,
    pub sensitivity: String,
    pub width: usize,
    pub height: usize,
    pub l17_cols: usize,
    pub l17_rows: usize,
    pub l17_total_tiles: u64,
    pub grid_cols: usize,
    pub grid_rows: usize,
    pub elapsed_ms: f64,
    pub tiles_per_sec: u64,
    pub total_stars: u64,
    pub total_bright: u64,
    pub colors: [u64; 4],
    pub cells: Vec<MacroTileCell>,
}

/// Per-tile record for spatial density heatmaps and CSV/JSON export.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct TileRecord {
    pub col: usize,
    pub row: usize,
    pub count: u64,
    pub bright: u64,
    pub blue: u64,
    pub white: u64,
    pub warm: u64,
    pub red: u64,
}

/// Rich scientific analytics aggregated across a DeepZoom mosaic scan:
/// luminosity histogram, 2D Color–Magnitude Diagram (CMD) grid, and density stats.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MosaicAnalytics {
    /// Star counts binned by smoothed peak luminance `[0..16, 16..32, ..., 240..256]` (16 bins).
    pub peak_luminance_hist: [u64; 16],
    /// Star counts binned by color index `(dR - dB) / (dR + dG + dB)` across 12 bins in `[-0.6, +0.6]`.
    pub color_index_hist: [u64; 12],
    /// 2D Color–Magnitude Diagram grid: `8` brightness bins × `8` color-index bins.
    pub cmd_grid_8x8: [[u64; 8]; 8],
    /// Count of empty/dark border tiles (0 stars detected).
    pub empty_tiles: u64,
    /// Median, p90, and p99 star counts among non-empty tiles.
    pub non_empty_median_per_tile: u64,
    pub non_empty_p90_per_tile: u64,
    pub non_empty_p99_per_tile: u64,
    /// Top 10 densest tiles `(col, row, count)`.
    pub top_dense_tiles: Vec<(usize, usize, u64)>,
}

/// Aggregated statistics across a mosaic or benchmark run.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSummary {
    pub engine: String,
    pub mode: String,
    pub mosaic: String,
    pub threads: usize,
    pub sensitivity: String,
    pub unique_tiles: usize,
    pub tiles_processed: u64,
    pub elapsed_ms: f64,
    pub tiles_per_sec: u64,
    pub total_stars: u64,
    pub total_bright: u64,
    pub total_faint: u64,
    pub avg_per_tile: f64,
    pub peak_tile: u64,
    pub colors: [u64; 4],
    pub checksum: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub analytics: Option<MosaicAnalytics>,
}

/// Single detected star in linear float32 science frames (Roman L2/L3 ASDF).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinearStar {
    pub x: f64,
    pub y: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ra_deg: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dec_deg: Option<f64>,
    pub peak_flux: f32,
    pub background: f32,
    pub net_flux: f32,
    pub snr: f32,
    pub aperture_flux: f32,
    pub psf_flux: f32,
    pub flux_err: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ab_mag: Option<f32>,
    pub fwhm_px: f32,
    pub sharpness: f32,
    pub roundness: f32,
    pub psf_chi2: f32,
    pub detection_pass: u8,
    pub is_blended: bool,
    pub is_extended: bool,
}

/// Magnitude bin in a luminosity function or completeness test.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MagBin {
    pub mag_min: f32,
    pub mag_max: f32,
    pub count: usize,
}

/// Artificial-star completeness bin.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletenessBin {
    pub ab_mag: f32,
    pub injected: usize,
    pub recovered: usize,
    pub completeness_pct: f64,
    pub median_pos_err_px: f64,
    pub median_mag_err: f64,
}

/// Summary report for a linear float32 science frame (Roman L2/L3 ASDF).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinearFrameSummary {
    pub path: String,
    pub width: usize,
    pub height: usize,
    pub filter: Option<String>,
    pub has_err_plane: bool,
    pub has_weight_plane: bool,
    pub has_wcs: bool,
    pub k_sigma: f32,
    pub deblend_passes: usize,
    pub elapsed_ms: f64,
    pub valid_pixels: usize,
    pub psf_stars_used: usize,
    pub psf_fwhm_px: f32,
    pub total_stars: usize,
    pub pass1_stars: usize,
    pub deblended_pass2_stars: usize,
    pub extended_sources: usize,
    pub median_snr: f32,
    pub max_snr: f32,
    pub median_ab_mag: Option<f32>,
    pub brightest_ab_mag: Option<f32>,
    pub total_aperture_flux: f64,
    pub luminosity_function: Vec<MagBin>,
}

/// Accumulator used inside each worker thread before final reduction.
#[derive(Debug, Default)]
pub struct WorkerAgg {
    pub tiles_processed: u64,
    pub total_stars: u64,
    pub total_bright: u64,
    pub blue: u64,
    pub white: u64,
    pub warm: u64,
    pub red: u64,
    pub peak_tile: u64,
    pub checksum: u128,
    pub records: Vec<TileRecord>,
    pub peak_luminance_hist: [u64; 16],
    pub color_index_hist: [u64; 12],
    pub cmd_grid_8x8: [[u64; 8]; 8],
}

impl WorkerAgg {
    pub fn merge(&mut self, other: Self) {
        self.tiles_processed += other.tiles_processed;
        self.total_stars += other.total_stars;
        self.total_bright += other.total_bright;
        self.blue += other.blue;
        self.white += other.white;
        self.warm += other.warm;
        self.red += other.red;
        self.peak_tile = self.peak_tile.max(other.peak_tile);
        self.checksum += other.checksum;
        if !other.records.is_empty() {
            self.records.extend(other.records);
        }
        for i in 0..16 {
            self.peak_luminance_hist[i] += other.peak_luminance_hist[i];
        }
        for i in 0..12 {
            self.color_index_hist[i] += other.color_index_hist[i];
        }
        for b in 0..8 {
            for c in 0..8 {
                self.cmd_grid_8x8[b][c] += other.cmd_grid_8x8[b][c];
            }
        }
    }
}

pub fn write_tiles_csv(path: &Path, records: &mut [TileRecord]) -> std::io::Result<()> {
    records.sort_unstable_by_key(|r| (r.row, r.col));
    let file = File::create(path)?;
    let mut w = BufWriter::new(file);
    writeln!(w, "col,row,count,bright,blue,white,warm,red")?;
    for r in records.iter() {
        writeln!(
            w,
            "{},{},{},{},{},{},{},{}",
            r.col, r.row, r.count, r.bright, r.blue, r.white, r.warm, r.red
        )?;
    }
    w.flush()
}

pub fn write_linear_stars_csv(path: &Path, stars: &[LinearStar]) -> std::io::Result<()> {
    let file = File::create(path)?;
    let mut w = BufWriter::new(file);
    writeln!(
        w,
        "x,y,ra_deg,dec_deg,peak_flux,background,net_flux,snr,aperture_flux,psf_flux,flux_err,ab_mag,fwhm_px,sharpness,roundness,psf_chi2,pass,is_blended,is_extended"
    )?;
    for s in stars {
        writeln!(
            w,
            "{:.3},{:.3},{},{},{:.6},{:.6},{:.6},{:.3},{:.6},{:.6},{:.6},{},{:.2},{:.3},{:.3},{:.3},{},{},{}",
            s.x,
            s.y,
            s.ra_deg.map(|v| format!("{v:.7}")).unwrap_or_default(),
            s.dec_deg.map(|v| format!("{v:.7}")).unwrap_or_default(),
            s.peak_flux,
            s.background,
            s.net_flux,
            s.snr,
            s.aperture_flux,
            s.psf_flux,
            s.flux_err,
            s.ab_mag.map(|v| format!("{v:.3}")).unwrap_or_default(),
            s.fwhm_px,
            s.sharpness,
            s.roundness,
            s.psf_chi2,
            s.detection_pass,
            s.is_blended,
            s.is_extended
        )?;
    }
    w.flush()
}
