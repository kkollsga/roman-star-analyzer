use clap::{Parser, Subcommand};
use roman_star_analyzer::config::Preset;
use roman_star_analyzer::detect::detect_stars_linear;
use roman_star_analyzer::io::asdf::{inspect_asdf, load_science_image};
use roman_star_analyzer::io::parquet_cat::load_parquet_catalog;
use roman_star_analyzer::stats::{write_linear_stars_csv, write_tiles_csv, LinearFrameSummary};
use roman_star_analyzer::{run_kernel_benchmark, run_tile_mosaic};
use serde::Serialize;
use std::path::PathBuf;
use std::time::Instant;

#[derive(Parser)]
#[command(
    name = "roman-star-analyzer",
    version,
    about = "High-performance star counting & photometric analysis for Roman Space Telescope mosaics and ASDF science frames"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Count & color-classify stars across a DeepZoom JPEG tile mosaic
    CountTiles {
        /// Directory containing DeepZoom tiles (sharded `r000/0_0.jpg` or flat `0_0.jpg`)
        #[arg(long)]
        dir: PathBuf,

        /// Sensitivity preset: conservative, balanced, or deep
        #[arg(long, default_value = "balanced")]
        sensitivity: String,

        /// Worker threads (defaults to all available CPU cores)
        #[arg(long)]
        threads: Option<usize>,

        /// Maximum number of tiles to process (0 = all)
        #[arg(long, default_value_t = 0)]
        limit: usize,

        /// Optional path to write per-tile counts & color breakdown as CSV
        #[arg(long)]
        export_csv: Option<PathBuf>,

        /// Optional path to write the run summary as pretty JSON
        #[arg(long)]
        export_json: Option<PathBuf>,
    },

    /// Benchmark pure star-detection compute throughput (pre-decoded in RAM) or E2E throughput
    Benchmark {
        /// Directory containing DeepZoom JPEG tiles
        #[arg(long)]
        dir: PathBuf,

        /// Mode: `kernel` (RAM-only compute) or `e2e` (I/O + JPEG decode + detect)
        #[arg(long, default_value = "kernel")]
        mode: String,

        /// Sensitivity preset: conservative, balanced, or deep
        #[arg(long, default_value = "balanced")]
        sensitivity: String,

        /// Worker threads (defaults to all available CPU cores)
        #[arg(long)]
        threads: Option<usize>,

        /// Number of unique tiles to load (0 = all)
        #[arg(long, default_value_t = 2000)]
        limit: usize,

        /// Repeats per tile in `kernel` mode
        #[arg(long, default_value_t = 4)]
        repeats: usize,
    },

    /// Inspect metadata, filter, and binary blocks of a Roman Space Telescope ASDF science file
    InspectAsdf {
        /// Path to a Roman `.asdf` file (L2 calibrated detector or L3 sky-cell coadd)
        path: PathBuf,
    },

    /// Run linear float32 star detection & aperture photometry on a Roman L2/L3 ASDF science frame
    CountAsdf {
        /// Path to a Roman `.asdf` file
        path: PathBuf,

        /// Detection threshold in local background sigma
        #[arg(long, default_value_t = 5.0)]
        k_sigma: f32,

        /// 4-axis ridge/spike rejection ratio
        #[arg(long, default_value_t = 0.15)]
        ridge_ratio: f32,

        /// Optional CSV path to export the full detected star catalog (x, y, flux, SNR)
        #[arg(long)]
        export_csv: Option<PathBuf>,
    },

    /// Cross-match our linear ASDF detector against an official STScI L4 `_cat.parquet` catalog
    CompareCatalog {
        /// Path to the Roman `.asdf` science image
        #[arg(long)]
        asdf: PathBuf,

        /// Path to the matching official STScI L4 `_cat.parquet` catalog
        #[arg(long)]
        catalog: PathBuf,

        /// Detection threshold in local background sigma
        #[arg(long, default_value_t = 3.0)]
        k_sigma: f32,

        /// 4-axis ridge/spike rejection ratio
        #[arg(long, default_value_t = 0.12)]
        ridge_ratio: f32,

        /// Cross-match radius in pixels
        #[arg(long, default_value_t = 2.0)]
        match_radius: f64,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CatalogComparison {
    filter: Option<String>,
    width: usize,
    height: usize,
    k_sigma: f32,
    ridge_ratio: f32,
    match_radius_px: f64,
    detect_ms: f64,
    official_catalog_rows: usize,
    official_with_xy: usize,
    official_x_col: Option<String>,
    official_y_col: Option<String>,
    detected_stars: usize,
    matched_stars: usize,
    precision_pct: f64,
    recall_pct: f64,
    f1_pct: f64,
    median_offset_px: f64,
}

fn default_threads(opt: Option<usize>) -> usize {
    opt.unwrap_or_else(|| {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
    })
}

fn main() {
    let cli = Cli::parse();

    match cli.command {
        Commands::CountTiles {
            dir,
            sensitivity,
            threads,
            limit,
            export_csv,
            export_json,
        } => {
            let preset = Preset::from_name(&sensitivity);
            let n_threads = default_threads(threads);
            let collect = export_csv.is_some();

            let (summary, mut records) =
                run_tile_mosaic(&dir, preset, n_threads, limit, collect).unwrap_or_else(|e| {
                    eprintln!("Error: {e}");
                    std::process::exit(1);
                });

            if let Some(csv_path) = export_csv {
                if let Err(e) = write_tiles_csv(&csv_path, &mut records) {
                    eprintln!("Failed to write CSV {}: {e}", csv_path.display());
                    std::process::exit(1);
                }
            }
            if let Some(json_path) = export_json {
                let pretty = serde_json::to_string_pretty(&summary).unwrap();
                if let Err(e) = std::fs::write(&json_path, pretty) {
                    eprintln!("Failed to write JSON {}: {e}", json_path.display());
                    std::process::exit(1);
                }
            }

            println!("{}", serde_json::to_string(&summary).unwrap());
        }

        Commands::Benchmark {
            dir,
            mode,
            sensitivity,
            threads,
            limit,
            repeats,
        } => {
            let preset = Preset::from_name(&sensitivity);
            let n_threads = default_threads(threads);

            let summary = if mode == "e2e" {
                run_tile_mosaic(&dir, preset, n_threads, limit, false)
                    .map(|(s, _)| s)
                    .unwrap_or_else(|e| {
                        eprintln!("Error: {e}");
                        std::process::exit(1);
                    })
            } else {
                run_kernel_benchmark(&dir, preset, n_threads, limit, repeats).unwrap_or_else(|e| {
                    eprintln!("Error: {e}");
                    std::process::exit(1);
                })
            };

            println!("{}", serde_json::to_string(&summary).unwrap());
        }

        Commands::InspectAsdf { path } => match inspect_asdf(&path) {
            Ok(meta) => println!("{}", serde_json::to_string_pretty(&meta).unwrap()),
            Err(e) => {
                eprintln!("Failed to inspect {}: {e}", path.display());
                std::process::exit(1);
            }
        },

        Commands::CountAsdf {
            path,
            k_sigma,
            ridge_ratio,
            export_csv,
        } => {
            let t0 = Instant::now();
            let img = load_science_image(&path).unwrap_or_else(|e| {
                eprintln!("Failed to load ASDF {}: {e}", path.display());
                std::process::exit(1);
            });

            let (stars, valid_pixels) =
                detect_stars_linear(&img.data, img.width, img.height, k_sigma, ridge_ratio);
            let elapsed_ms = (t0.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;

            if let Some(csv_path) = export_csv {
                if let Err(e) = write_linear_stars_csv(&csv_path, &stars) {
                    eprintln!("Failed to write star catalog {}: {e}", csv_path.display());
                    std::process::exit(1);
                }
            }

            let median_snr = if stars.is_empty() {
                0.0
            } else {
                stars[stars.len() / 2].snr
            };
            let max_snr = stars.first().map(|s| s.snr).unwrap_or(0.0);
            let total_aperture_flux: f64 = stars.iter().map(|s| s.aperture_flux as f64).sum();

            let summary = LinearFrameSummary {
                path: path.display().to_string(),
                width: img.width,
                height: img.height,
                filter: img.filter,
                k_sigma,
                elapsed_ms,
                valid_pixels,
                total_stars: stars.len(),
                median_snr: (median_snr * 100.0).round() / 100.0,
                max_snr: (max_snr * 100.0).round() / 100.0,
                total_aperture_flux: (total_aperture_flux * 100.0).round() / 100.0,
            };
            println!("{}", serde_json::to_string_pretty(&summary).unwrap());
        }

        Commands::CompareCatalog {
            asdf,
            catalog,
            k_sigma,
            ridge_ratio,
            match_radius,
        } => {
            let img = load_science_image(&asdf).unwrap_or_else(|e| {
                eprintln!("Failed to load ASDF {}: {e}", asdf.display());
                std::process::exit(1);
            });
            let (cat_summary, cat_stars) = load_parquet_catalog(&catalog).unwrap_or_else(|e| {
                eprintln!("Failed to load Parquet {}: {e}", catalog.display());
                std::process::exit(1);
            });

            let t0 = Instant::now();
            let (detected, _valid) =
                detect_stars_linear(&img.data, img.width, img.height, k_sigma, ridge_ratio);
            let detect_ms = (t0.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;

            // Spatial hash grid (cell size = 8 px) for O(N) one-to-one nearest-neighbor cross-match.
            let cell = 8usize;
            let gcols = img.width.div_ceil(cell) + 1;
            let grows = img.height.div_ceil(cell) + 1;
            let mut grid: Vec<Vec<usize>> = vec![Vec::new(); gcols * grows];
            for (ci, cs) in cat_stars.iter().enumerate() {
                if cs.x >= 0.0 && cs.y >= 0.0 {
                    let gx = ((cs.x as usize) / cell).min(gcols - 1);
                    let gy = ((cs.y as usize) / cell).min(grows - 1);
                    grid[gy * gcols + gx].push(ci);
                }
            }

            let r2 = match_radius * match_radius;
            let mut cat_used = vec![false; cat_stars.len()];
            let mut offsets = Vec::new();

            for d in &detected {
                let dx0 = d.x as f64;
                let dy0 = d.y as f64;
                let gx = (d.x / cell).min(gcols - 1);
                let gy = (d.y / cell).min(grows - 1);
                let mut best: Option<(usize, f64)> = None;

                for ny in gy.saturating_sub(1)..=(gy + 1).min(grows - 1) {
                    for nx in gx.saturating_sub(1)..=(gx + 1).min(gcols - 1) {
                        for &ci in &grid[ny * gcols + nx] {
                            if cat_used[ci] {
                                continue;
                            }
                            let dd_x = cat_stars[ci].x - dx0;
                            let dd_y = cat_stars[ci].y - dy0;
                            let dist2 = dd_x * dd_x + dd_y * dd_y;
                            if dist2 <= r2 && best.is_none_or(|(_, b)| dist2 < b) {
                                best = Some((ci, dist2));
                            }
                        }
                    }
                }
                if let Some((ci, dist2)) = best {
                    cat_used[ci] = true;
                    offsets.push(dist2.sqrt());
                }
            }

            offsets.sort_by(|a, b| a.total_cmp(b));
            let matched = offsets.len();
            let precision = if detected.is_empty() {
                0.0
            } else {
                100.0 * matched as f64 / detected.len() as f64
            };
            let recall = if cat_stars.is_empty() {
                0.0
            } else {
                100.0 * matched as f64 / cat_stars.len() as f64
            };
            let f1 = if precision + recall > 0.0 {
                2.0 * precision * recall / (precision + recall)
            } else {
                0.0
            };
            let median_offset = if offsets.is_empty() {
                0.0
            } else {
                offsets[offsets.len() / 2]
            };

            let report = CatalogComparison {
                filter: img.filter,
                width: img.width,
                height: img.height,
                k_sigma,
                ridge_ratio,
                match_radius_px: match_radius,
                detect_ms,
                official_catalog_rows: cat_summary.total_rows,
                official_with_xy: cat_summary.stars_with_xy,
                official_x_col: cat_summary.x_column,
                official_y_col: cat_summary.y_column,
                detected_stars: detected.len(),
                matched_stars: matched,
                precision_pct: (precision * 100.0).round() / 100.0,
                recall_pct: (recall * 100.0).round() / 100.0,
                f1_pct: (f1 * 100.0).round() / 100.0,
                median_offset_px: (median_offset * 1000.0).round() / 1000.0,
            };
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
        }
    }
}
