pub mod config;
pub mod detect;
pub mod io;
pub mod planet;
pub mod stats;
pub mod timeseries;

use config::{MosaicGeometry, Preset, TileBounds};
use detect::{detect_stars_rgb, detect_stars_rgb_with_analytics, Scratch};
use io::jpeg::TjDecompressor;
use io::tiles::{list_available_tiles, TileCoord, TileReader};
use stats::{MosaicAnalytics, RunSummary, TileRecord, WorkerAgg};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Barrier;
use std::thread;
use std::time::Instant;

const BATCH_SIZE: usize = 8;

/// Runs an end-to-end multi-threaded star count over a DeepZoom JPEG tile directory.
///
/// If `collect_records` is `true`, returns every per-tile `TileRecord` alongside
/// the aggregated `RunSummary` (useful for CSV/JSON heatmap export).
pub fn run_tile_mosaic(
    dir: &Path,
    preset: Preset,
    threads: usize,
    limit: usize,
    collect_records: bool,
    collect_analytics: bool,
) -> std::io::Result<(RunSummary, Vec<TileRecord>)> {
    let geom = MosaicGeometry::load_near(dir);
    let tiles = list_available_tiles(dir, &geom, limit);
    if tiles.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("No DeepZoom JPEG tiles found in {}", dir.display()),
        ));
    }

    let n_threads = threads.max(1).min(tiles.len());
    let cols = geom.cols();
    let cursor = AtomicUsize::new(0);
    let barrier = Barrier::new(n_threads + 1);

    let mut total = WorkerAgg::default();
    let elapsed_secs = thread::scope(|s| {
        let handles: Vec<_> = (0..n_threads)
            .map(|_| {
                s.spawn(|| {
                    let mut dec = TjDecompressor::new();
                    let mut reader = TileReader::new(dir);
                    let mut rgb_buf = vec![0u8; 264 * 264 * 3];
                    let mut scratch = Scratch::new();
                    let mut agg = WorkerAgg::default();

                    barrier.wait();

                    loop {
                        let start = cursor.fetch_add(BATCH_SIZE, Ordering::Relaxed);
                        if start >= tiles.len() {
                            break;
                        }
                        let end = (start + BATCH_SIZE).min(tiles.len());
                        for tc in &tiles[start..end] {
                            if let Ok(jpg) = reader.read(tc) {
                                if let Some((w, h)) = dec.decode_rgb(jpg, &mut rgb_buf) {
                                    let bounds = TileBounds::from_tile(tc.col, tc.row, w, h, &geom);
                                    let res = if collect_analytics {
                                        detect_stars_rgb_with_analytics(
                                            &rgb_buf[..w * h * 3],
                                            bounds,
                                            preset,
                                            &mut scratch,
                                            Some(&mut agg),
                                        )
                                    } else {
                                        detect_stars_rgb(
                                            &rgb_buf[..w * h * 3],
                                            bounds,
                                            preset,
                                            &mut scratch,
                                        )
                                    };
                                    agg.tiles_processed += 1;
                                    agg.total_stars += res.count;
                                    agg.total_bright += res.bright;
                                    agg.blue += res.blue;
                                    agg.white += res.white;
                                    agg.warm += res.warm;
                                    agg.red += res.red;
                                    agg.peak_tile = agg.peak_tile.max(res.count);
                                    agg.checksum +=
                                        res.count as u128 * (tc.row * cols + tc.col + 1) as u128;
                                    if collect_records || collect_analytics {
                                        agg.records.push(TileRecord {
                                            col: tc.col,
                                            row: tc.row,
                                            count: res.count,
                                            bright: res.bright,
                                            blue: res.blue,
                                            white: res.white,
                                            warm: res.warm,
                                            red: res.red,
                                        });
                                    }
                                }
                            }
                        }
                    }
                    agg
                })
            })
            .collect();

        barrier.wait();
        let t0 = Instant::now();
        for h in handles {
            total.merge(h.join().expect("worker panicked"));
        }
        t0.elapsed().as_secs_f64()
    });

    let records = std::mem::take(&mut total.records);
    let analytics = if collect_analytics {
        Some(build_mosaic_analytics(&total, &records))
    } else {
        None
    };
    let summary = build_summary(
        "e2e",
        &geom.id,
        n_threads,
        preset,
        tiles.len(),
        elapsed_secs,
        &total,
        analytics,
    );
    Ok((summary, if collect_records { records } else { Vec::new() }))
}

struct DecodedTile {
    rgb: Vec<u8>,
    bounds: TileBounds,
    col: usize,
    row: usize,
}

/// Pre-decodes tiles into RAM and benchmarks pure multi-threaded star-detection
/// compute throughput (`repeats` full passes over `tiles`).
pub fn run_kernel_benchmark(
    dir: &Path,
    preset: Preset,
    threads: usize,
    limit: usize,
    repeats: usize,
) -> std::io::Result<RunSummary> {
    let geom = MosaicGeometry::load_near(dir);
    let tiles = list_available_tiles(dir, &geom, limit);
    if tiles.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("No DeepZoom JPEG tiles found in {}", dir.display()),
        ));
    }

    let n_threads = threads.max(1).min(tiles.len());
    let repeats = repeats.max(1);
    let cols = geom.cols();

    // Decode all target tiles in parallel before starting the compute timer.
    let decoded = decode_tiles_parallel(dir, &geom, &tiles, n_threads);

    let total_work = decoded.len() * repeats;
    let cursor = AtomicUsize::new(0);
    let barrier = Barrier::new(n_threads + 1);
    let mut total = WorkerAgg::default();

    let elapsed_secs = thread::scope(|s| {
        let handles: Vec<_> = (0..n_threads)
            .map(|_| {
                s.spawn(|| {
                    let mut scratch = Scratch::new();
                    let mut agg = WorkerAgg::default();
                    barrier.wait();

                    loop {
                        let start = cursor.fetch_add(BATCH_SIZE, Ordering::Relaxed);
                        if start >= total_work {
                            break;
                        }
                        let end = (start + BATCH_SIZE).min(total_work);
                        for work_i in start..end {
                            let rep = work_i / decoded.len();
                            let dt = &decoded[work_i - rep * decoded.len()];
                            let res = detect_stars_rgb(&dt.rgb, dt.bounds, preset, &mut scratch);
                            agg.tiles_processed += 1;
                            if rep == 0 {
                                agg.total_stars += res.count;
                                agg.total_bright += res.bright;
                                agg.blue += res.blue;
                                agg.white += res.white;
                                agg.warm += res.warm;
                                agg.red += res.red;
                                agg.peak_tile = agg.peak_tile.max(res.count);
                                agg.checksum +=
                                    res.count as u128 * (dt.row * cols + dt.col + 1) as u128;
                            }
                        }
                    }
                    agg
                })
            })
            .collect();

        barrier.wait();
        let t0 = Instant::now();
        for h in handles {
            total.merge(h.join().expect("worker panicked"));
        }
        t0.elapsed().as_secs_f64()
    });

    Ok(build_summary(
        "kernel",
        &geom.id,
        n_threads,
        preset,
        tiles.len(),
        elapsed_secs,
        &total,
        None,
    ))
}

fn decode_tiles_parallel(
    dir: &Path,
    geom: &MosaicGeometry,
    tiles: &[TileCoord],
    n_threads: usize,
) -> Vec<DecodedTile> {
    let cursor = AtomicUsize::new(0);
    let chunks: Vec<Vec<(usize, DecodedTile)>> = thread::scope(|s| {
        let handles: Vec<_> = (0..n_threads)
            .map(|_| {
                s.spawn(|| {
                    let mut dec = TjDecompressor::new();
                    let mut reader = TileReader::new(dir);
                    let mut local = Vec::new();
                    loop {
                        let start = cursor.fetch_add(16, Ordering::Relaxed);
                        if start >= tiles.len() {
                            break;
                        }
                        let end = (start + 16).min(tiles.len());
                        for (idx, tc) in tiles[start..end].iter().enumerate() {
                            if let Ok(jpg) = reader.read(tc) {
                                let mut rgb = Vec::new();
                                if let Some((w, h)) = dec.decode_rgb(jpg, &mut rgb) {
                                    rgb.truncate(w * h * 3);
                                    let bounds =
                                        TileBounds::from_tile(tc.col, tc.row, w, h, geom);
                                    local.push((
                                        start + idx,
                                        DecodedTile {
                                            rgb,
                                            bounds,
                                            col: tc.col,
                                            row: tc.row,
                                        },
                                    ));
                                }
                            }
                        }
                    }
                    local
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("decoder panicked"))
            .collect()
    });

    let mut ordered: Vec<(usize, DecodedTile)> = chunks.into_iter().flatten().collect();
    ordered.sort_unstable_by_key(|(idx, _)| *idx);
    ordered.into_iter().map(|(_, dt)| dt).collect()
}

fn build_mosaic_analytics(total: &WorkerAgg, records: &[TileRecord]) -> MosaicAnalytics {
    let mut empty_tiles = 0u64;
    let mut non_empty: Vec<u64> = Vec::with_capacity(records.len());
    let mut top: Vec<(usize, usize, u64)> = Vec::new();

    for r in records {
        if r.count == 0 {
            empty_tiles += 1;
        } else {
            non_empty.push(r.count);
            if top.len() < 10 {
                top.push((r.col, r.row, r.count));
                if top.len() == 10 {
                    top.sort_unstable_by_key(|a| std::cmp::Reverse(a.2));
                }
            } else if r.count > top[9].2 {
                top[9] = (r.col, r.row, r.count);
                top.sort_unstable_by_key(|a| std::cmp::Reverse(a.2));
            }
        }
    }
    top.sort_unstable_by_key(|a| std::cmp::Reverse(a.2));
    non_empty.sort_unstable();

    let pct = |p: usize| -> u64 {
        if non_empty.is_empty() {
            0
        } else {
            let idx = (non_empty.len() - 1) * p / 100;
            non_empty[idx]
        }
    };

    MosaicAnalytics {
        peak_luminance_hist: total.peak_luminance_hist,
        color_index_hist: total.color_index_hist,
        cmd_grid_8x8: total.cmd_grid_8x8,
        empty_tiles,
        non_empty_median_per_tile: pct(50),
        non_empty_p90_per_tile: pct(90),
        non_empty_p99_per_tile: pct(99),
        top_dense_tiles: top,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_summary(
    mode: &str,
    mosaic: &str,
    threads: usize,
    preset: Preset,
    unique_tiles: usize,
    elapsed_secs: f64,
    total: &WorkerAgg,
    analytics: Option<MosaicAnalytics>,
) -> RunSummary {
    let elapsed_ms = (elapsed_secs * 1000.0 * 100.0).round() / 100.0;
    let tiles_per_sec = if elapsed_secs > 0.0 {
        (total.tiles_processed as f64 / elapsed_secs).round() as u64
    } else {
        0
    };
    let avg_per_tile = if unique_tiles > 0 {
        ((total.total_stars as f64 / unique_tiles as f64) * 100.0).round() / 100.0
    } else {
        0.0
    };
    RunSummary {
        engine: "roman-star-analyzer".to_string(),
        mode: mode.to_string(),
        mosaic: mosaic.to_string(),
        threads,
        sensitivity: preset.name.to_string(),
        unique_tiles,
        tiles_processed: total.tiles_processed,
        elapsed_ms,
        tiles_per_sec,
        total_stars: total.total_stars,
        total_bright: total.total_bright,
        total_faint: total.total_stars.saturating_sub(total.total_bright),
        avg_per_tile,
        peak_tile: total.peak_tile,
        colors: [total.blue, total.white, total.warm, total.red],
        checksum: total.checksum.to_string(),
        analytics,
    }
}
