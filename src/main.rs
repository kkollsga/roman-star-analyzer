use clap::{Parser, Subcommand};
use roman_star_analyzer::config::Preset;
use roman_star_analyzer::detect::detect_stars_linear;
use roman_star_analyzer::io::asdf::{inspect_asdf, load_science_image};
use roman_star_analyzer::stats::{write_linear_stars_csv, write_tiles_csv, LinearFrameSummary};
use roman_star_analyzer::{run_kernel_benchmark, run_tile_mosaic};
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
    }
}
