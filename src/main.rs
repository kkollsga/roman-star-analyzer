use clap::{Parser, Subcommand};
use roman_star_analyzer::archive::{ApertureChoice, RomanArchive};
use roman_star_analyzer::config::Preset;
use roman_star_analyzer::detect::{detect_stars_linear, run_completeness_test, LinearDetectConfig};
use roman_star_analyzer::io::asdf::{inspect_asdf, load_science_image};
use roman_star_analyzer::io::parquet_cat::load_parquet_catalog;
use roman_star_analyzer::stats::{write_linear_stars_csv, write_tiles_csv, LinearFrameSummary};
use roman_star_analyzer::timeseries::{
    ingest_l2_series, reanalyze_archive, IngestConfig, ReanalyzeConfig,
};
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

        /// Include luminosity histogram, 2D CMD grid, percentiles, and top-dense tiles in JSON
        #[arg(long, default_value_t = true)]
        analytics: bool,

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

    /// Inspect metadata, WCS, filter, and binary blocks of a Roman Space Telescope ASDF science file
    InspectAsdf {
        /// Path to a Roman `.asdf` file (L2 calibrated detector or L3 sky-cell coadd)
        path: PathBuf,
    },

    /// Run linear float32 PSF-photometry & iterative deblending on a Roman L2/L3 ASDF science frame
    CountAsdf {
        /// Path to a Roman `.asdf` file
        path: PathBuf,

        /// Detection threshold in per-pixel matched-filter sigma
        #[arg(long, default_value_t = 5.0)]
        k_sigma: f32,

        /// Number of PSF-subtraction deblending passes (1 = single pass, 2 = subtract & re-detect)
        #[arg(long, default_value_t = 2)]
        deblend_passes: usize,

        /// Optional CSV path to export the full detected star catalog (x, y, RA, Dec, AB mag, SNR, morphology)
        #[arg(long)]
        export_csv: Option<PathBuf>,
    },

    /// Cross-match our linear ASDF PSF-photometry detector against an official STScI L4 `_cat.parquet` catalog
    CompareCatalog {
        /// Path to the Roman `.asdf` science image
        #[arg(long)]
        asdf: PathBuf,

        /// Path to the matching official STScI L4 `_cat.parquet` catalog
        #[arg(long)]
        catalog: PathBuf,

        /// Detection threshold in matched-filter sigma
        #[arg(long, default_value_t = 5.0)]
        k_sigma: f32,

        /// Number of PSF-subtraction deblending passes
        #[arg(long, default_value_t = 2)]
        deblend_passes: usize,

        /// Cross-match radius in pixels
        #[arg(long, default_value_t = 2.0)]
        match_radius: f64,
    },

    /// Run an artificial-star completeness & photometric accuracy test on a Roman ASDF science frame
    Completeness {
        /// Path to the Roman `.asdf` science image
        path: PathBuf,

        /// Detection threshold in matched-filter sigma
        #[arg(long, default_value_t = 5.0)]
        k_sigma: f32,

        /// Number of PSF-subtraction deblending passes
        #[arg(long, default_value_t = 2)]
        deblend_passes: usize,

        /// Artificial stars injected per magnitude bin
        #[arg(long, default_value_t = 250)]
        stars_per_bin: usize,
    },

    /// Incrementally stream Roman L2 `.asdf` exposures into a condensed archive (`manifest.json` +
    /// LZ4 multi-aperture epochs + optional float16 stamp cubes), skipping already-processed obs IDs
    IngestL2 {
        /// Condensed archive directory (also accepts `--out`)
        #[arg(long, alias = "out")]
        archive: PathBuf,

        /// Maximum number of bright stars tracked in the master catalog (set on epoch 0)
        #[arg(long, default_value_t = 4000)]
        max_stars: usize,

        /// Aperture for initial analysis (`r15`, `r25`, or `r35`; all 3 are always archived)
        #[arg(long, default_value = "r25")]
        aperture: String,

        /// Maximum number of top variable/transit/lens Proof Packets to save
        #[arg(long, default_value_t = 12)]
        top_candidates: usize,

        /// Skip archiving `15x15` float16 postage-stamp cubes (ultra-compact ~2,300x mode)
        #[arg(long, default_value_t = false)]
        no_stamps: bool,

        /// Keep downloaded raw `.asdf` files instead of discarding after extraction
        #[arg(long, default_value_t = false)]
        keep_raw: bool,

        /// List of S3 URLs or local `.asdf` paths to ingest (duplicates already in manifest are skipped)
        #[arg(required = true)]
        sources: Vec<String>,
    },

    /// Inspect a condensed Roman L2 archive: list every processed exposure, time span, and compression
    Status {
        /// Path to a condensed archive directory created by `ingest-l2`
        #[arg(long)]
        archive: PathBuf,

        /// Print a compact human-readable table instead of JSON
        #[arg(long, default_value_t = false)]
        table: bool,
    },

    /// Re-run zeropointing, variability vetting, BLS transit & Paczyński microlensing detection,
    /// and Proof Packet generation completely offline from a condensed archive (zero S3 fetches)
    Reanalyze {
        /// Path to a condensed archive directory created by `ingest-l2`
        #[arg(long)]
        archive: PathBuf,

        /// Aperture to analyze (`r15`, `r25`, or `r35`)
        #[arg(long, default_value = "r25")]
        aperture: String,

        /// Maximum number of top variable/transit/lens Proof Packets to save
        #[arg(long, default_value_t = 12)]
        top_candidates: usize,

        /// Minimum reduced chi-squared variability threshold
        #[arg(long, default_value_t = 4.0)]
        min_chi2: f32,

        /// Systematic photometric noise floor in percent (default: 0.6%)
        #[arg(long, default_value_t = 0.6)]
        sys_floor_pct: f32,

        /// Skip writing flat `analysis/lightcurves.csv` (faster for very large archives)
        #[arg(long, default_value_t = false)]
        no_csv: bool,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CatalogComparison {
    filter: Option<String>,
    width: usize,
    height: usize,
    has_err_plane: bool,
    has_wcs: bool,
    k_sigma: f32,
    deblend_passes: usize,
    match_radius_px: f64,
    detect_ms: f64,
    psf_stars_used: usize,
    psf_fwhm_px: f32,
    official_catalog_rows: usize,
    official_with_xy: usize,
    official_x_col: Option<String>,
    official_y_col: Option<String>,
    detected_stars: usize,
    pass1_stars: usize,
    deblended_pass2_stars: usize,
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
            analytics,
            export_csv,
            export_json,
        } => {
            let preset = Preset::from_name(&sensitivity);
            let n_threads = default_threads(threads);
            let collect = export_csv.is_some();

            let (summary, mut records) = run_tile_mosaic(
                &dir, preset, n_threads, limit, collect, analytics,
            )
            .unwrap_or_else(|e| {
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

            println!("{}", serde_json::to_string_pretty(&summary).unwrap());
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
                run_tile_mosaic(&dir, preset, n_threads, limit, false, false)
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
            deblend_passes,
            export_csv,
        } => {
            let t0 = Instant::now();
            let img = load_science_image(&path).unwrap_or_else(|e| {
                eprintln!("Failed to load ASDF {}: {e}", path.display());
                std::process::exit(1);
            });

            let cfg = LinearDetectConfig {
                k_sigma,
                deblend_passes: deblend_passes.max(1),
                ..Default::default()
            };
            let out = detect_stars_linear(
                &img.data,
                img.err.as_deref(),
                img.weight.as_deref(),
                img.wcs.as_ref(),
                img.width,
                img.height,
                cfg,
            );
            let elapsed_ms = (t0.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;

            if let Some(csv_path) = export_csv {
                if let Err(e) = write_linear_stars_csv(&csv_path, &out.stars) {
                    eprintln!("Failed to write star catalog {}: {e}", csv_path.display());
                    std::process::exit(1);
                }
            }

            let pass1_stars = out.stars.iter().filter(|s| s.detection_pass == 1).count();
            let deblended_pass2_stars = out.stars.iter().filter(|s| s.detection_pass >= 2).count();
            let extended_sources = out.stars.iter().filter(|s| s.is_extended).count();
            let median_snr = if out.stars.is_empty() {
                0.0
            } else {
                out.stars[out.stars.len() / 2].snr
            };
            let max_snr = out.stars.first().map(|s| s.snr).unwrap_or(0.0);
            let mut mags: Vec<f32> = out.stars.iter().filter_map(|s| s.ab_mag).collect();
            mags.sort_by(|a, b| a.total_cmp(b));
            let median_ab_mag = mags
                .get(mags.len() / 2)
                .map(|&v| (v * 100.0).round() / 100.0);
            let brightest_ab_mag = mags.first().map(|&v| (v * 100.0).round() / 100.0);
            let total_aperture_flux: f64 = out.stars.iter().map(|s| s.aperture_flux as f64).sum();

            let summary = LinearFrameSummary {
                path: path.display().to_string(),
                width: img.width,
                height: img.height,
                filter: img.filter,
                has_err_plane: img.err.is_some(),
                has_weight_plane: img.weight.is_some(),
                has_wcs: img.wcs.is_some(),
                k_sigma,
                deblend_passes: cfg.deblend_passes,
                elapsed_ms,
                valid_pixels: out.valid_pixels,
                psf_stars_used: out.psf_stars_used,
                psf_fwhm_px: (out.psf_fwhm_px * 100.0).round() / 100.0,
                total_stars: out.stars.len(),
                pass1_stars,
                deblended_pass2_stars,
                extended_sources,
                median_snr: (median_snr * 100.0).round() / 100.0,
                max_snr: (max_snr * 100.0).round() / 100.0,
                median_ab_mag,
                brightest_ab_mag,
                total_aperture_flux: (total_aperture_flux * 100.0).round() / 100.0,
                luminosity_function: out.luminosity_function,
            };
            println!("{}", serde_json::to_string_pretty(&summary).unwrap());
        }

        Commands::CompareCatalog {
            asdf,
            catalog,
            k_sigma,
            deblend_passes,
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

            let cfg = LinearDetectConfig {
                k_sigma,
                deblend_passes: deblend_passes.max(1),
                ..Default::default()
            };
            let t0 = Instant::now();
            let out = detect_stars_linear(
                &img.data,
                img.err.as_deref(),
                img.weight.as_deref(),
                img.wcs.as_ref(),
                img.width,
                img.height,
                cfg,
            );
            let detect_ms = (t0.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;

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

            for d in &out.stars {
                let gx = (d.x.max(0.0) as usize / cell).min(gcols - 1);
                let gy = (d.y.max(0.0) as usize / cell).min(grows - 1);
                let mut best: Option<(usize, f64)> = None;

                for ny in gy.saturating_sub(1)..=(gy + 1).min(grows - 1) {
                    for nx in gx.saturating_sub(1)..=(gx + 1).min(gcols - 1) {
                        for &ci in &grid[ny * gcols + nx] {
                            if cat_used[ci] {
                                continue;
                            }
                            let dd_x = cat_stars[ci].x - d.x;
                            let dd_y = cat_stars[ci].y - d.y;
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
            let precision = if out.stars.is_empty() {
                0.0
            } else {
                100.0 * matched as f64 / out.stars.len() as f64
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
            let median_offset = offsets.get(offsets.len() / 2).copied().unwrap_or(0.0);
            let pass1_stars = out.stars.iter().filter(|s| s.detection_pass == 1).count();
            let deblended_pass2_stars = out.stars.iter().filter(|s| s.detection_pass >= 2).count();

            let report = CatalogComparison {
                filter: img.filter,
                width: img.width,
                height: img.height,
                has_err_plane: img.err.is_some(),
                has_wcs: img.wcs.is_some(),
                k_sigma,
                deblend_passes: cfg.deblend_passes,
                match_radius_px: match_radius,
                detect_ms,
                psf_stars_used: out.psf_stars_used,
                psf_fwhm_px: (out.psf_fwhm_px * 100.0).round() / 100.0,
                official_catalog_rows: cat_summary.total_rows,
                official_with_xy: cat_summary.stars_with_xy,
                official_x_col: cat_summary.x_column,
                official_y_col: cat_summary.y_column,
                detected_stars: out.stars.len(),
                pass1_stars,
                deblended_pass2_stars,
                matched_stars: matched,
                precision_pct: (precision * 100.0).round() / 100.0,
                recall_pct: (recall * 100.0).round() / 100.0,
                f1_pct: (f1 * 100.0).round() / 100.0,
                median_offset_px: (median_offset * 1000.0).round() / 1000.0,
            };
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
        }

        Commands::Completeness {
            path,
            k_sigma,
            deblend_passes,
            stars_per_bin,
        } => {
            let img = load_science_image(&path).unwrap_or_else(|e| {
                eprintln!("Failed to load ASDF {}: {e}", path.display());
                std::process::exit(1);
            });
            let cfg = LinearDetectConfig {
                k_sigma,
                deblend_passes: deblend_passes.max(1),
                ..Default::default()
            };
            let bins = run_completeness_test(
                &img.data,
                img.err.as_deref(),
                img.weight.as_deref(),
                img.wcs.as_ref(),
                img.width,
                img.height,
                cfg,
                stars_per_bin.max(10),
            );
            println!("{}", serde_json::to_string_pretty(&bins).unwrap());
        }

        Commands::IngestL2 {
            archive,
            max_stars,
            aperture,
            top_candidates,
            no_stamps,
            keep_raw,
            sources,
        } => {
            let ap = ApertureChoice::from_name(&aperture).unwrap_or_else(|| {
                eprintln!("Unknown aperture '{aperture}' (use r15, r25, or r35)");
                std::process::exit(1);
            });
            let cfg = IngestConfig {
                max_stars,
                store_stamps: !no_stamps,
                keep_raw,
                reanalyze: ReanalyzeConfig {
                    aperture: ap,
                    top_candidates,
                    ..Default::default()
                },
            };
            let (summary, _packets) =
                ingest_l2_series(&sources, &archive, &cfg).unwrap_or_else(|e| {
                    eprintln!("L2 ingest failed: {e}");
                    std::process::exit(1);
                });
            println!("{}", serde_json::to_string_pretty(&summary).unwrap());
        }

        Commands::Status { archive, table } => {
            let arc = RomanArchive::open_existing(&archive).unwrap_or_else(|e| {
                eprintln!("Failed to open archive: {e}");
                std::process::exit(1);
            });
            let report = arc.status_report().unwrap_or_else(|e| {
                eprintln!("Failed to read archive status: {e}");
                std::process::exit(1);
            });
            if table {
                println!(
                    "Archive: {} (schema v{}, extractor v{})",
                    report.archive_dir, report.schema_version, report.extractor_version
                );
                println!(
                    "Filter: {} | Stars: {} | Epochs: {} | Span: {:.2}h ({:.2}d) | Stamps: {}",
                    report.filter.as_deref().unwrap_or("unknown"),
                    report.master_stars_count,
                    report.epochs_ingested,
                    report.time_span_hours,
                    report.time_span_days,
                    if report.stamps_archived {
                        "yes (15x15 f16)"
                    } else {
                        "no"
                    }
                );
                println!(
                    "Storage: {:.2} GB raw -> {:.2} MB archived ({:.1}x compression)\n",
                    report.raw_bytes_ingested_total as f64 / 1e9,
                    report.archive_bytes_total as f64 / 1e6,
                    report.compression_ratio
                );
                println!(
                    "{:<4} {:<44} {:<20} {:>7} {:>8} {:>7}",
                    "#", "obs_id", "start_time", "t(h)", "rms(px)", "zp_r25"
                );
                for (i, ep) in report.epochs.iter().enumerate() {
                    println!(
                        "{:<4} {:<44} {:<20} {:>7.2} {:>8.3} {:>7.4}",
                        i,
                        ep.obs_id,
                        &ep.start_time[..ep.start_time.len().min(19)],
                        ep.hours_since_start,
                        ep.align_rms_px,
                        ep.zeropoint_r25_est
                    );
                }
            } else {
                println!("{}", serde_json::to_string_pretty(&report).unwrap());
            }
        }

        Commands::Reanalyze {
            archive,
            aperture,
            top_candidates,
            min_chi2,
            sys_floor_pct,
            no_csv,
        } => {
            let ap = ApertureChoice::from_name(&aperture).unwrap_or_else(|| {
                eprintln!("Unknown aperture '{aperture}' (use r15, r25, or r35)");
                std::process::exit(1);
            });
            let arc = RomanArchive::open_existing(&archive).unwrap_or_else(|e| {
                eprintln!("Failed to open archive: {e}");
                std::process::exit(1);
            });
            let cfg = ReanalyzeConfig {
                aperture: ap,
                top_candidates,
                min_chi2_red: min_chi2,
                sys_floor_frac: (sys_floor_pct / 100.0).max(0.0005),
                export_csv: !no_csv,
            };
            let (summary, _packets) = reanalyze_archive(&arc, &cfg).unwrap_or_else(|e| {
                eprintln!("Reanalysis failed: {e}");
                std::process::exit(1);
            });
            println!("{}", serde_json::to_string_pretty(&summary).unwrap());
        }
    }
}
