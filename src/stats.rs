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
}

/// Single detected star in linear float32 science frames (ASDF).
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct LinearStar {
    pub x: usize,
    pub y: usize,
    pub peak_flux: f32,
    pub background: f32,
    pub net_flux: f32,
    pub snr: f32,
    pub aperture_flux: f32,
}

/// Summary report for a linear float32 science frame (Roman L2/L3 ASDF).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinearFrameSummary {
    pub path: String,
    pub width: usize,
    pub height: usize,
    pub filter: Option<String>,
    pub k_sigma: f32,
    pub elapsed_ms: f64,
    pub valid_pixels: usize,
    pub total_stars: usize,
    pub median_snr: f32,
    pub max_snr: f32,
    pub total_aperture_flux: f64,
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
    writeln!(w, "x,y,peak_flux,background,net_flux,snr,aperture_flux")?;
    for s in stars {
        writeln!(
            w,
            "{},{},{:.6},{:.6},{:.6},{:.3},{:.6}",
            s.x, s.y, s.peak_flux, s.background, s.net_flux, s.snr, s.aperture_flux
        )?;
    }
    w.flush()
}
