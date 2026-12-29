use crate::archive::{
    ApertureChoice, ArchiveEpochEntry, ArchiveManifest, ArchiveStar, RawStarEpoch, RomanArchive,
    ARCHIVE_SCHEMA_VERSION,
};
use crate::detect::{detect_stars_linear, LinearDetectConfig};
use crate::io::asdf::{load_science_image, AsdfScienceImage};
use crate::planet::{analyze_light_curve, PlanetAnalysis};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

pub const STAMP_HALF: usize = 7;
pub const STAMP_SIZE: usize = STAMP_HALF * 2 + 1; // 15x15 postage stamp

/// Matched coordinate pair `((ref_x, ref_y), (obs_x, obs_y))` for affine astrometry.
pub type PointPair = ((f64, f64), (f64, f64));

/// 6-parameter 2D affine distortion & roll transform:
/// `x' = a0 + a1*x + a2*y`, `y' = b0 + b1*x + b2*y`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Affine2D {
    pub a0: f64,
    pub a1: f64,
    pub a2: f64,
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
}

impl Default for Affine2D {
    fn default() -> Self {
        Self::identity()
    }
}

impl Affine2D {
    pub const fn identity() -> Self {
        Self {
            a0: 0.0,
            a1: 1.0,
            a2: 0.0,
            b0: 0.0,
            b1: 0.0,
            b2: 1.0,
        }
    }

    #[inline]
    pub fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        (
            self.a0 + self.a1 * x + self.a2 * y,
            self.b0 + self.b1 * x + self.b2 * y,
        )
    }

    /// Fits a 6-parameter affine transform `(x, y) -> (xp, yp)` via 3x3 normal equations.
    pub fn fit(pairs: &[PointPair]) -> Option<Self> {
        if pairs.len() < 3 {
            return None;
        }
        const CX: f64 = 2044.0;
        const CY: f64 = 2044.0;
        const SC: f64 = 2044.0;

        let mut ata = [[0.0f64; 3]; 3];
        let mut bx = [0.0f64; 3];
        let mut by = [0.0f64; 3];

        for &((x, y), (xp, yp)) in pairs {
            let u = (x - CX) / SC;
            let v = (y - CY) / SC;
            let row = [1.0, u, v];
            for r in 0..3 {
                for c in 0..3 {
                    ata[r][c] += row[r] * row[c];
                }
                bx[r] += row[r] * xp;
                by[r] += row[r] * yp;
            }
        }

        let px = solve_3x3(ata, bx)?;
        let py = solve_3x3(ata, by)?;

        let a1 = px[1] / SC;
        let a2 = px[2] / SC;
        let a0 = px[0] - a1 * CX - a2 * CY;

        let b1 = py[1] / SC;
        let b2 = py[2] / SC;
        let b0 = py[0] - b1 * CX - b2 * CY;

        Some(Self {
            a0,
            a1,
            a2,
            b0,
            b1,
            b2,
        })
    }
}

fn solve_3x3(mut a: [[f64; 3]; 3], mut b: [f64; 3]) -> Option<[f64; 3]> {
    for col in 0..3 {
        let mut piv = col;
        for r in (col + 1)..3 {
            if a[r][col].abs() > a[piv][col].abs() {
                piv = r;
            }
        }
        if a[piv][col].abs() < 1e-12 {
            return None;
        }
        a.swap(col, piv);
        b.swap(col, piv);
        let d = a[col][col];
        for r in (col + 1)..3 {
            let f = a[r][col] / d;
            for c in col..3 {
                a[r][c] -= f * a[col][c];
            }
            b[r] -= f * b[col];
        }
    }
    let mut x = [0.0f64; 3];
    for r in (0..3).rev() {
        let mut s = b[r];
        for c in (r + 1)..3 {
            s -= a[r][c] * x[c];
        }
        x[r] = s / a[r][r];
    }
    Some(x)
}

/// Configuration for streaming L2 ingestion into a persistent `RomanArchive`.
#[derive(Debug, Clone)]
pub struct IngestConfig {
    pub max_stars: usize,
    pub store_stamps: bool,
    pub keep_raw: bool,
    pub reanalyze: ReanalyzeConfig,
}

impl Default for IngestConfig {
    fn default() -> Self {
        Self {
            max_stars: 4000,
            store_stamps: true,
            keep_raw: false,
            reanalyze: ReanalyzeConfig::default(),
        }
    }
}

/// Configuration for offline detection / planet-model re-analysis on an existing `RomanArchive`.
#[derive(Debug, Clone)]
pub struct ReanalyzeConfig {
    pub aperture: ApertureChoice,
    pub top_candidates: usize,
    pub min_chi2_red: f32,
    pub sys_floor_frac: f32,
    pub export_csv: bool,
}

impl Default for ReanalyzeConfig {
    fn default() -> Self {
        Self {
            aperture: ApertureChoice::R25,
            top_candidates: 12,
            min_chi2_red: 4.0,
            sys_floor_frac: 0.006,
            export_csv: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpochMeta {
    pub epoch_idx: usize,
    pub source_uri: String,
    pub obs_id: String,
    pub start_time: String,
    pub hours_since_start: f64,
    pub filter: Option<String>,
    pub raw_bytes: u64,
    pub shift_x: f64,
    pub shift_y: f64,
    pub rotation_arcsec: f64,
    pub align_rms_px: f64,
    pub zeropoint_scale: f64,
    pub matched_align_stars: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LightCurvePoint {
    pub epoch_idx: usize,
    pub hours: f64,
    pub flux: f32,
    pub flux_err: f32,
    pub rel_flux: f32,
    pub ab_mag: f32,
    pub dx_px: f32,
    pub dy_px: f32,
    pub dq_clean: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComparisonStarCurve {
    pub star_id: usize,
    pub x: f64,
    pub y: f64,
    pub distance_px: f64,
    pub median_ab_mag: f32,
    pub rel_fluxes: Vec<f32>,
}

/// Self-contained scientific Proof Packet for one variable / transit / microlensing candidate.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProofPacket {
    pub star_id: usize,
    pub classification: String,
    pub vetting_status: String,
    pub aperture_used: String,
    pub x_ref: f64,
    pub y_ref: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ra_deg: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dec_deg: Option<f64>,
    pub ra_v1: Option<f64>,
    pub dec_v1: Option<f64>,
    pub median_ab_mag: f32,
    pub median_snr: f32,
    pub amplitude_mag: f32,
    pub var_chi2_red: f32,
    pub von_neumann_eta: f32,
    pub max_dip_sigma: f32,
    pub max_spike_sigma: f32,
    pub aperture_blend_ratio: f32,
    pub fwhm_px: f32,
    pub sharpness: f32,
    pub roundness: f32,
    pub is_extended: bool,
    pub centroid_rms_px: f32,
    pub event_centroid_shift_px: f32,
    pub ref_epoch: usize,
    pub min_epoch: usize,
    pub max_epoch: usize,
    pub planet_analysis: PlanetAnalysis,
    pub light_curve: Vec<LightCurvePoint>,
    pub comparison_stars: Vec<ComparisonStarCurve>,
    pub stamp_size: usize,
    pub stamp_ref: Vec<f32>,
    pub stamp_min: Vec<f32>,
    pub stamp_max: Vec<f32>,
    pub stamp_diff: Vec<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeSeriesSummary {
    pub archive_dir: String,
    pub aperture_used: String,
    pub epochs_processed: usize,
    pub epochs_newly_ingested: usize,
    pub epochs_skipped_duplicate: usize,
    pub time_span_hours: f64,
    pub filter: Option<String>,
    pub raw_bytes_streamed: u64,
    pub archive_bytes_total: u64,
    pub compression_ratio: f64,
    pub master_stars_monitored: usize,
    pub median_quiet_rms_pct: f64,
    pub variable_candidates_found: usize,
    pub proof_packets_saved: usize,
    pub elapsed_sec: f64,
    pub epochs: Vec<EpochMeta>,
}

/// Incrementally streams Roman L2 `.asdf` exposures into a persistent `RomanArchive`.
///
/// - Automatically skips any `obs_id` already recorded in `manifest.json` (zero redundant downloads).
/// - Extracts 3 concentric sub-pixel apertures (`r = 1.5, 2.5, 3.5 px`), sky background,
///   sub-pixel centroids, raw DQ bitmasks, and optional `15 x 15` float16 cutouts per epoch.
/// - Immediately deletes temporary downloaded `.asdf` files after atomic LZ4 persistence.
/// - Runs offline `reanalyze_archive` at the end to generate `analysis/` outputs & Proof Packets.
pub fn ingest_l2_series(
    sources: &[String],
    archive_dir: &Path,
    cfg: &IngestConfig,
) -> io::Result<(TimeSeriesSummary, Vec<ProofPacket>)> {
    if sources.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Provide at least one L2 `.asdf` exposure URL or local path",
        ));
    }

    let archive = RomanArchive::open_or_create(archive_dir)?;
    let tmp_dir = archive_dir.join("_stream_tmp");
    fs::create_dir_all(&tmp_dir)?;

    let t_start = Instant::now();
    let l2_pixel_scale = 0.11f64;
    let l2_pixel_sr = (l2_pixel_scale / 3600.0).to_radians().powi(2);

    let (mut manifest, mut catalog) = if archive.has_manifest() {
        (archive.load_manifest()?, archive.load_catalog()?)
    } else {
        (
            ArchiveManifest {
                schema_version: ARCHIVE_SCHEMA_VERSION,
                extractor_version: env!("CARGO_PKG_VERSION").to_string(),
                filter: None,
                ra_v1: None,
                dec_v1: None,
                pixel_scale_arcsec: l2_pixel_scale,
                pixel_area_sr: l2_pixel_sr,
                stamp_size: STAMP_SIZE,
                master_obs_id: String::new(),
                master_stars_count: 0,
                stamps_archived: cfg.store_stamps,
                raw_bytes_ingested_total: 0,
                archive_bytes_total: 0,
                compression_ratio: 0.0,
                epochs: Vec::new(),
            },
            Vec::new(),
        )
    };

    let mut seen_obs = manifest.obs_id_set();
    let mut newly_ingested = 0usize;
    let mut skipped_dup = 0usize;

    for (idx, src) in sources.iter().enumerate() {
        let obs_id = source_obs_id(src);
        if seen_obs.contains(&obs_id) {
            skipped_dup += 1;
            eprintln!(
                "[skip {}/{}] {} (already in archive)",
                idx + 1,
                sources.len(),
                obs_id
            );
            continue;
        }

        let (local_path, is_temp, file_size) = materialize_source(src, &tmp_dir, idx)?;
        let img = load_science_image(&local_path)?;
        if is_temp && !cfg.keep_raw {
            let _ = fs::remove_file(&local_path);
        }

        let start_str = img
            .start_time
            .clone()
            .unwrap_or_else(|| format!("epoch-{:04}", manifest.epochs.len()));
        let (clean, valid, bg_global) = preprocess_l2_frame(&img);

        if catalog.is_empty() {
            // Initialize Master Star Catalog from the first ingested exposure.
            let det_cfg = LinearDetectConfig {
                k_sigma: 10.0,
                deblend_passes: 1,
                ..Default::default()
            };
            let det = detect_stars_linear(
                &clean,
                img.err.as_deref(),
                None,
                img.wcs.as_ref(),
                img.width,
                img.height,
                det_cfg,
            );

            let margin = 24.0;
            let mut selected: Vec<_> = det
                .stars
                .into_iter()
                .filter(|s| {
                    s.x >= margin
                        && s.x < (img.width as f64 - margin)
                        && s.y >= margin
                        && s.y < (img.height as f64 - margin)
                        && s.aperture_flux > 0.0
                        && s.snr >= 18.0
                })
                .collect();
            selected.sort_unstable_by(|a, b| b.snr.total_cmp(&a.snr));
            selected.truncate(cfg.max_stars.max(10));

            catalog = selected
                .into_iter()
                .enumerate()
                .map(|(id, s)| ArchiveStar {
                    id,
                    x_ref: s.x,
                    y_ref: s.y,
                    ra_deg: s.ra_deg,
                    dec_deg: s.dec_deg,
                    ref_flux_r15: 0.0,
                    ref_flux_r25: 0.0,
                    ref_flux_r35: 0.0,
                    ref_snr: s.snr,
                    fwhm_px: s.fwhm_px,
                    sharpness: s.sharpness,
                    roundness: s.roundness,
                    psf_chi2: s.psf_chi2,
                    is_extended: s.is_extended,
                })
                .collect();

            let (raw_obs, stamps) = extract_multi_aperture_epoch(
                &clean,
                &valid,
                img.err.as_deref(),
                img.dq.as_deref(),
                img.width,
                img.height,
                bg_global,
                &catalog,
                Affine2D::identity(),
                cfg.store_stamps,
            );

            for (star, r) in catalog.iter_mut().zip(raw_obs.iter()) {
                star.ref_flux_r15 = r.flux_r15;
                star.ref_flux_r25 = r.flux_r25;
                star.ref_flux_r35 = r.flux_r35;
            }
            archive.save_catalog(&catalog)?;

            let epoch_file = archive.save_epoch_records(&obs_id, &raw_obs)?;
            let stamp_file = if cfg.store_stamps {
                Some(archive.save_epoch_stamps(&obs_id, STAMP_SIZE, &stamps)?)
            } else {
                None
            };

            manifest.filter = img.filter.clone();
            manifest.ra_v1 = img.ra_v1;
            manifest.dec_v1 = img.dec_v1;
            manifest.master_obs_id = obs_id.clone();
            manifest.master_stars_count = catalog.len();
            manifest.stamps_archived = cfg.store_stamps;
            manifest.raw_bytes_ingested_total += file_size;
            manifest.epochs.push(ArchiveEpochEntry {
                obs_id: obs_id.clone(),
                source_uri: src.clone(),
                start_time: start_str,
                hours_since_start: 0.0,
                filter: img.filter.clone(),
                raw_bytes: file_size,
                epoch_file,
                stamp_file,
                affine: Affine2D::identity(),
                shift_x: 0.0,
                shift_y: 0.0,
                rotation_arcsec: 0.0,
                align_rms_px: 0.0,
                matched_align_stars: catalog.len(),
                global_sky_bg: bg_global,
                zeropoint_r25_est: 1.0,
            });
            normalize_epoch_chronology(&mut manifest);
            archive.save_manifest(&mut manifest)?;
            seen_obs.insert(obs_id.clone());
            newly_ingested += 1;

            eprintln!(
                "[ingest {}/{}] {} | master_stars={} | raw={:.1} MB | archived",
                idx + 1,
                sources.len(),
                obs_id,
                catalog.len(),
                file_size as f64 / 1e6
            );
        } else {
            let (affine, align_rms, matched_n) =
                align_epoch_affine(&clean, img.err.as_deref(), img.width, img.height, &catalog);
            let (cx_new, cy_new) = affine.apply(2044.0, 2044.0);
            let shift_x = cx_new - 2044.0;
            let shift_y = cy_new - 2044.0;
            let rot_arcsec = affine.b1.atan2(affine.a1).to_degrees() * 3600.0;

            let want_stamps = cfg.store_stamps && manifest.stamps_archived;
            let (raw_obs, stamps) = extract_multi_aperture_epoch(
                &clean,
                &valid,
                img.err.as_deref(),
                img.dq.as_deref(),
                img.width,
                img.height,
                bg_global,
                &catalog,
                affine,
                want_stamps,
            );

            let zp_r25 = compute_differential_zeropoint(&catalog, &raw_obs, ApertureChoice::R25);
            let epoch_file = archive.save_epoch_records(&obs_id, &raw_obs)?;
            let stamp_file = if want_stamps {
                Some(archive.save_epoch_stamps(&obs_id, STAMP_SIZE, &stamps)?)
            } else {
                None
            };

            manifest.raw_bytes_ingested_total += file_size;
            manifest.epochs.push(ArchiveEpochEntry {
                obs_id: obs_id.clone(),
                source_uri: src.clone(),
                start_time: start_str,
                hours_since_start: 0.0,
                filter: img.filter.clone(),
                raw_bytes: file_size,
                epoch_file,
                stamp_file,
                affine,
                shift_x: (shift_x * 1000.0).round() / 1000.0,
                shift_y: (shift_y * 1000.0).round() / 1000.0,
                rotation_arcsec: (rot_arcsec * 100.0).round() / 100.0,
                align_rms_px: (align_rms * 1000.0).round() / 1000.0,
                matched_align_stars: matched_n,
                global_sky_bg: bg_global,
                zeropoint_r25_est: (zp_r25 as f64 * 10000.0).round() / 10000.0,
            });
            normalize_epoch_chronology(&mut manifest);
            archive.save_manifest(&mut manifest)?;
            seen_obs.insert(obs_id.clone());
            newly_ingested += 1;

            eprintln!(
                "[ingest {}/{}] {} | shift=({:+.2},{:+.2})px rot={:+.1}\" rms={:.3}px ({} stars) | zp={:.4}",
                idx + 1,
                sources.len(),
                obs_id,
                shift_x,
                shift_y,
                rot_arcsec,
                align_rms,
                matched_n,
                zp_r25
            );
        }
    }

    let _ = fs::remove_dir_all(&tmp_dir);

    let (mut summary, packets) = reanalyze_archive(&archive, &cfg.reanalyze)?;
    summary.epochs_newly_ingested = newly_ingested;
    summary.epochs_skipped_duplicate = skipped_dup;
    summary.elapsed_sec = (t_start.elapsed().as_secs_f64() * 100.0).round() / 100.0;
    fs::write(
        archive.analysis_dir().join("run_summary.json"),
        serde_json::to_string_pretty(&summary).unwrap(),
    )?;

    Ok((summary, packets))
}

/// Runs the complete differential zeropointing, variability vetting, BLS transit search,
/// Paczyński microlensing fit, and Proof Packet builder completely offline from a
/// condensed `RomanArchive` (zero network, zero raw `.asdf` files!).
pub fn reanalyze_archive(
    archive: &RomanArchive,
    cfg: &ReanalyzeConfig,
) -> io::Result<(TimeSeriesSummary, Vec<ProofPacket>)> {
    let t0 = Instant::now();
    let mut manifest = archive.load_manifest()?;
    let catalog = archive.load_catalog()?;

    if manifest.epochs.len() < 2 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Archive at {} has only {} epoch(s); at least 2 are required for time-series analysis",
                archive.root().display(),
                manifest.epochs.len()
            ),
        ));
    }

    normalize_epoch_chronology(&mut manifest);
    let n_epochs = manifest.epochs.len();
    let n_stars = catalog.len();

    // Load all packed LZ4 epoch records into memory and apply differential zeropointing for `cfg.aperture`.
    let mut epoch_metas: Vec<EpochMeta> = Vec::with_capacity(n_epochs);
    let mut zp_scales: Vec<f32> = Vec::with_capacity(n_epochs);
    let mut flux_table: Vec<Vec<f32>> = vec![Vec::with_capacity(n_epochs); n_stars];
    let mut err_table: Vec<Vec<f32>> = vec![Vec::with_capacity(n_epochs); n_stars];
    let mut r15_table: Vec<Vec<f32>> = vec![Vec::with_capacity(n_epochs); n_stars];
    let mut r35_table: Vec<Vec<f32>> = vec![Vec::with_capacity(n_epochs); n_stars];
    let mut dx_table: Vec<Vec<f32>> = vec![Vec::with_capacity(n_epochs); n_stars];
    let mut dy_table: Vec<Vec<f32>> = vec![Vec::with_capacity(n_epochs); n_stars];
    let mut clean_table: Vec<Vec<bool>> = vec![Vec::with_capacity(n_epochs); n_stars];

    for (ei, ep) in manifest.epochs.iter().enumerate() {
        let recs = archive.load_epoch_records(&ep.epoch_file)?;
        if recs.len() != n_stars {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "Epoch {} star count {} != catalog size {}",
                    ep.obs_id,
                    recs.len(),
                    n_stars
                ),
            ));
        }

        let zp = if ep.obs_id == manifest.master_obs_id {
            1.0
        } else {
            compute_differential_zeropoint(&catalog, &recs, cfg.aperture)
        };
        zp_scales.push(zp);

        for (si, r) in recs.iter().enumerate() {
            let f = r.flux(cfg.aperture) * zp;
            let fe = r.flux_err * zp;
            flux_table[si].push(f);
            err_table[si].push(fe);
            r15_table[si].push(r.flux_r15 * zp);
            r35_table[si].push(r.flux_r35 * zp);
            dx_table[si].push(r.dx_px);
            dy_table[si].push(r.dy_px);
            clean_table[si].push(r.dq_clean() && r.in_bounds());
        }

        epoch_metas.push(EpochMeta {
            epoch_idx: ei,
            source_uri: ep.source_uri.clone(),
            obs_id: ep.obs_id.clone(),
            start_time: ep.start_time.clone(),
            hours_since_start: ep.hours_since_start,
            filter: ep.filter.clone(),
            raw_bytes: ep.raw_bytes,
            shift_x: ep.shift_x,
            shift_y: ep.shift_y,
            rotation_arcsec: ep.rotation_arcsec,
            align_rms_px: ep.align_rms_px,
            zeropoint_scale: (zp as f64 * 10000.0).round() / 10000.0,
            matched_align_stars: ep.matched_align_stars,
        });
    }

    // Score every star for variability, smoothness (von Neumann eta), and quiet-star RMS.
    struct StarScore {
        si: usize,
        chi2_red: f32,
        eta: f32,
        amp_mag: f32,
        max_dip_sig: f32,
        max_spike_sig: f32,
        med_f: f32,
        med_mag: f32,
        min_ep: usize,
        max_ep: usize,
    }

    let mut star_scores: Vec<StarScore> = Vec::new();
    let mut median_fluxes = vec![0.0f32; n_stars];
    let mut median_mags = vec![25.0f32; n_stars];
    let mut star_var_chi2 = vec![0.0f32; n_stars];
    let mut all_rms_pct: Vec<f64> = Vec::with_capacity(n_stars);

    for si in 0..n_stars {
        let mut clean_fluxes: Vec<f32> = (0..n_epochs)
            .filter(|&ei| {
                clean_table[si][ei] && flux_table[si][ei].is_finite() && flux_table[si][ei] > 0.0
            })
            .map(|ei| flux_table[si][ei])
            .collect();
        if clean_fluxes.len() < (n_epochs * 3 / 4).max(2) {
            continue;
        }
        clean_fluxes.sort_by(|a, b| a.total_cmp(b));
        let med_f = clean_fluxes[clean_fluxes.len() / 2];
        median_fluxes[si] = med_f;
        let med_mag = flux_to_ab_mag(med_f, manifest.pixel_area_sr);
        median_mags[si] = med_mag;

        let rels: Vec<f64> = (0..n_epochs)
            .filter(|&ei| {
                clean_table[si][ei] && flux_table[si][ei].is_finite() && flux_table[si][ei] > 0.0
            })
            .map(|ei| (flux_table[si][ei] / med_f) as f64)
            .collect();
        let mean_r = rels.iter().sum::<f64>() / rels.len() as f64;
        let var_r =
            rels.iter().map(|r| (r - mean_r).powi(2)).sum::<f64>() / (rels.len() - 1).max(1) as f64;
        all_rms_pct.push(var_r.sqrt() * 100.0);

        let diff_sq = rels.windows(2).map(|w| (w[1] - w[0]).powi(2)).sum::<f64>()
            / (rels.len() - 1).max(1) as f64;
        let eta = if var_r > 1e-9 {
            (diff_sq / var_r) as f32
        } else {
            2.0
        };

        let sys_err = med_f * cfg.sys_floor_frac;
        let mut chi2 = 0.0f64;
        let mut n_good = 0usize;
        let mut max_dip_sig = 0.0f32;
        let mut max_spike_sig = 0.0f32;
        let mut min_f = f32::INFINITY;
        let mut max_f = f32::NEG_INFINITY;
        let mut min_ep = 0usize;
        let mut max_ep = 0usize;

        for ei in 0..n_epochs {
            let f = flux_table[si][ei];
            if !clean_table[si][ei] || !f.is_finite() || f <= 0.0 {
                continue;
            }
            let fe = err_table[si][ei];
            let sig = (fe * fe + sys_err * sys_err).sqrt().max(1e-6);
            let dev = (f - med_f) / sig;
            chi2 += (dev as f64) * (dev as f64);
            n_good += 1;
            if -dev > max_dip_sig {
                max_dip_sig = -dev;
            }
            if dev > max_spike_sig {
                max_spike_sig = dev;
            }
            if f < min_f {
                min_f = f;
                min_ep = ei;
            }
            if f > max_f {
                max_f = f;
                max_ep = ei;
            }
        }
        if n_good < 2 || min_f <= 0.0 {
            continue;
        }
        let chi2_red = (chi2 / (n_good - 1) as f64) as f32;
        star_var_chi2[si] = chi2_red;
        let amp_mag = (2.5 * (max_f / min_f).log10()).abs();

        if chi2_red >= cfg.min_chi2_red
            && (0.008..=4.0).contains(&amp_mag)
            && catalog[si].ref_snr >= 25.0
        {
            star_scores.push(StarScore {
                si,
                chi2_red,
                eta,
                amp_mag,
                max_dip_sig,
                max_spike_sig,
                med_f,
                med_mag,
                min_ep,
                max_ep,
            });
        }
    }

    all_rms_pct.sort_by(|a, b| a.total_cmp(b));
    let median_quiet_rms_pct = if all_rms_pct.is_empty() {
        0.0
    } else {
        (all_rms_pct[all_rms_pct.len() / 2] * 100.0).round() / 100.0
    };

    star_scores.sort_by(|a, b| {
        let smooth_a = 1.0 / a.eta.clamp(0.15, 2.5);
        let smooth_b = 1.0 / b.eta.clamp(0.15, 2.5);
        let sa = (a.max_dip_sig.max(a.max_spike_sig) * 2.0 + a.chi2_red.sqrt()) * smooth_a;
        let sb = (b.max_dip_sig.max(b.max_spike_sig) * 2.0 + b.chi2_red.sqrt()) * smooth_b;
        sb.total_cmp(&sa)
    });
    let variable_candidates_found = star_scores.len();

    let top_scores: Vec<StarScore> = star_scores.into_iter().take(cfg.top_candidates).collect();
    let top_indices: Vec<usize> = top_scores.iter().map(|s| s.si).collect();

    // Load 15x15 cutouts ONLY for the selected top candidate stars from `stamps/*.stamps.lz4`!
    let n_st = manifest.stamp_size * manifest.stamp_size;
    let mut cand_stamps: Vec<Vec<Vec<f32>>> =
        vec![vec![vec![0.0f32; n_st]; n_epochs]; top_indices.len()];
    let mut have_any_stamps = false;
    if !top_indices.is_empty() {
        for (ei, ep) in manifest.epochs.iter().enumerate() {
            if let Some(ref sf) = ep.stamp_file {
                if let Ok((_, ep_stamps)) = archive.load_epoch_stamps(sf) {
                    have_any_stamps = true;
                    let zp = zp_scales[ei];
                    for (ci, &si) in top_indices.iter().enumerate() {
                        if let Some(st) = ep_stamps.get(si) {
                            for k in 0..n_st.min(st.len()) {
                                cand_stamps[ci][ei][k] = st[k] * zp;
                            }
                        }
                    }
                }
            }
        }
    }

    let mut packets: Vec<ProofPacket> = Vec::with_capacity(top_scores.len());
    for (ci, sc) in top_scores.into_iter().enumerate() {
        let si = sc.si;
        let ms = &catalog[si];

        let mut lc_points = Vec::with_capacity(n_epochs);
        let mut hrs = Vec::with_capacity(n_epochs);
        let mut rfl = Vec::with_capacity(n_epochs);
        let mut rer = Vec::with_capacity(n_epochs);

        for (ei, em) in epoch_metas.iter().enumerate() {
            let f = flux_table[si][ei];
            let fe = err_table[si][ei];
            let rel_f = if sc.med_f > 0.0 { f / sc.med_f } else { 1.0 };
            let rel_e = if sc.med_f > 0.0 {
                (fe / sc.med_f).max(cfg.sys_floor_frac)
            } else {
                0.02
            };
            hrs.push(em.hours_since_start);
            rfl.push(rel_f);
            rer.push(rel_e);
            lc_points.push(LightCurvePoint {
                epoch_idx: ei,
                hours: em.hours_since_start,
                flux: (f * 100.0).round() / 100.0,
                flux_err: (fe * 100.0).round() / 100.0,
                rel_flux: (rel_f * 10000.0).round() / 10000.0,
                ab_mag: (flux_to_ab_mag(f.max(1e-3), manifest.pixel_area_sr) * 1000.0).round()
                    / 1000.0,
                dx_px: (dx_table[si][ei] * 1000.0).round() / 1000.0,
                dy_px: (dy_table[si][ei] * 1000.0).round() / 1000.0,
                dq_clean: clean_table[si][ei],
            });
        }

        let planet_analysis = analyze_light_curve(&hrs, &rfl, &rer, 1.0, 0.5);

        let classification = if let Some(ref tr) = planet_analysis.transit {
            if tr.bls_snr >= 6.0 && tr.regime != "eclipsing_binary" {
                "transit_candidate"
            } else if sc.max_dip_sig >= 6.0 && sc.max_dip_sig > sc.max_spike_sig * 1.25 {
                "eclipsing_binary"
            } else if sc.max_spike_sig >= 6.0 && sc.max_spike_sig > sc.max_dip_sig * 1.25 {
                "brightening_or_lens"
            } else if sc.eta < 1.1 {
                "pulsating_variable"
            } else {
                "variable_star"
            }
        } else if sc.max_spike_sig >= 6.0 && sc.max_spike_sig > sc.max_dip_sig * 1.25 {
            "brightening_or_lens"
        } else if sc.max_dip_sig >= 6.0 && sc.max_dip_sig > sc.max_spike_sig * 1.25 {
            "eclipsing_binary"
        } else if sc.eta < 1.1 {
            "pulsating_variable"
        } else {
            "variable_star"
        }
        .to_string();

        // Multi-aperture blend diagnostic: ratio of wide (r=3.5) to tight (r=1.5) aperture flux.
        let mut ratios_blend: Vec<f32> = (0..n_epochs)
            .filter(|&ei| clean_table[si][ei] && r15_table[si][ei] > 1.0 && r35_table[si][ei] > 1.0)
            .map(|ei| r35_table[si][ei] / r15_table[si][ei])
            .collect();
        ratios_blend.sort_by(|a, b| a.total_cmp(b));
        let aperture_blend_ratio = ratios_blend
            .get(ratios_blend.len() / 2)
            .copied()
            .unwrap_or(1.0);

        // Centroid-shift vetting.
        let extreme_ep = if sc.max_dip_sig >= sc.max_spike_sig {
            sc.min_ep
        } else {
            sc.max_ep
        };
        let mut cent_sq = 0.0f64;
        let mut cent_n = 0usize;
        for ei in 0..n_epochs {
            if clean_table[si][ei] {
                let dx = dx_table[si][ei];
                let dy = dy_table[si][ei];
                cent_sq += (dx * dx + dy * dy) as f64;
                cent_n += 1;
            }
        }
        let centroid_rms = if cent_n > 0 {
            (cent_sq / cent_n as f64).sqrt() as f32
        } else {
            0.0
        };
        let event_shift = dx_table[si][extreme_ep].hypot(dy_table[si][extreme_ep]);
        let vetting_status = if event_shift <= 0.25 && centroid_rms <= 0.25 {
            "PASS"
        } else if event_shift <= 0.50 {
            "CHECK_CENTROID"
        } else {
            "BLEND_WARNING"
        }
        .to_string();

        // 4 nearest quiet comparison stars of similar AB magnitude.
        let mut comp_cands: Vec<(usize, f64)> = catalog
            .iter()
            .enumerate()
            .filter(|&(j, other)| {
                j != si
                    && median_fluxes[j] > 0.0
                    && star_var_chi2[j] > 0.0
                    && star_var_chi2[j] < 2.2
                    && (median_mags[j] - sc.med_mag).abs() <= 0.8
                    && (other.x_ref - ms.x_ref).hypot(other.y_ref - ms.y_ref) >= 20.0
            })
            .map(|(j, other)| (j, (other.x_ref - ms.x_ref).hypot(other.y_ref - ms.y_ref)))
            .collect();
        comp_cands.sort_by(|a, b| a.1.total_cmp(&b.1));

        let comparison_stars: Vec<ComparisonStarCurve> = comp_cands
            .into_iter()
            .take(4)
            .map(|(j, dist)| {
                let mf = median_fluxes[j];
                let rels: Vec<f32> = flux_table[j]
                    .iter()
                    .map(|&f| ((f / mf) * 10000.0).round() / 10000.0)
                    .collect();
                ComparisonStarCurve {
                    star_id: catalog[j].id,
                    x: (catalog[j].x_ref * 100.0).round() / 100.0,
                    y: (catalog[j].y_ref * 100.0).round() / 100.0,
                    distance_px: (dist * 10.0).round() / 10.0,
                    median_ab_mag: (median_mags[j] * 100.0).round() / 100.0,
                    rel_fluxes: rels,
                }
            })
            .collect();

        // Median reference, min, max, and difference 15x15 stamps from archived stamp cubes.
        let mut stamp_ref = vec![0.0f32; n_st];
        let mut stamp_min = vec![0.0f32; n_st];
        let mut stamp_max = vec![0.0f32; n_st];
        let mut stamp_diff = vec![0.0f32; n_st];
        if have_any_stamps {
            let mut col_vals = Vec::with_capacity(n_epochs);
            for k in 0..n_st {
                col_vals.clear();
                for ei in 0..n_epochs {
                    if clean_table[si][ei] {
                        col_vals.push(cand_stamps[ci][ei][k]);
                    }
                }
                if !col_vals.is_empty() {
                    let mid = col_vals.len() / 2;
                    let (_, m, _) = col_vals.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
                    stamp_ref[k] = (*m * 10.0).round() / 10.0;
                }
            }
            stamp_min = cand_stamps[ci][sc.min_ep]
                .iter()
                .map(|&v| (v * 10.0).round() / 10.0)
                .collect();
            stamp_max = cand_stamps[ci][sc.max_ep]
                .iter()
                .map(|&v| (v * 10.0).round() / 10.0)
                .collect();
            let extreme_stamp = if sc.max_dip_sig >= sc.max_spike_sig {
                &stamp_min
            } else {
                &stamp_max
            };
            stamp_diff = extreme_stamp
                .iter()
                .zip(stamp_ref.iter())
                .map(|(&e, &r)| ((e - r) * 10.0).round() / 10.0)
                .collect();
        }

        packets.push(ProofPacket {
            star_id: ms.id,
            classification,
            vetting_status,
            aperture_used: cfg.aperture.as_str().to_string(),
            x_ref: (ms.x_ref * 100.0).round() / 100.0,
            y_ref: (ms.y_ref * 100.0).round() / 100.0,
            ra_deg: ms.ra_deg.map(|v| (v * 1e7).round() / 1e7),
            dec_deg: ms.dec_deg.map(|v| (v * 1e7).round() / 1e7),
            ra_v1: manifest.ra_v1,
            dec_v1: manifest.dec_v1,
            median_ab_mag: (sc.med_mag * 100.0).round() / 100.0,
            median_snr: (ms.ref_snr * 10.0).round() / 10.0,
            amplitude_mag: (sc.amp_mag * 1000.0).round() / 1000.0,
            var_chi2_red: (sc.chi2_red * 100.0).round() / 100.0,
            von_neumann_eta: (sc.eta * 1000.0).round() / 1000.0,
            max_dip_sigma: (sc.max_dip_sig * 100.0).round() / 100.0,
            max_spike_sigma: (sc.max_spike_sig * 100.0).round() / 100.0,
            aperture_blend_ratio: (aperture_blend_ratio * 1000.0).round() / 1000.0,
            fwhm_px: (ms.fwhm_px * 100.0).round() / 100.0,
            sharpness: (ms.sharpness * 100.0).round() / 100.0,
            roundness: (ms.roundness * 1000.0).round() / 1000.0,
            is_extended: ms.is_extended,
            centroid_rms_px: (centroid_rms * 1000.0).round() / 1000.0,
            event_centroid_shift_px: (event_shift * 1000.0).round() / 1000.0,
            ref_epoch: 0,
            min_epoch: sc.min_ep,
            max_epoch: sc.max_ep,
            planet_analysis,
            light_curve: lc_points,
            comparison_stars,
            stamp_size: manifest.stamp_size,
            stamp_ref,
            stamp_min,
            stamp_max,
            stamp_diff,
        });
    }

    let analysis_dir = archive.analysis_dir();
    fs::create_dir_all(&analysis_dir)?;

    if cfg.export_csv {
        let lc_path = analysis_dir.join("lightcurves.csv");
        let mut w = BufWriter::new(File::create(&lc_path)?);
        writeln!(
            w,
            "star_id,x_ref,y_ref,epoch_idx,hours,flux,flux_err,ab_mag,dx_px,dy_px,dq_clean"
        )?;
        for (si, ms) in catalog.iter().enumerate() {
            for (ei, em) in epoch_metas.iter().enumerate() {
                let f = flux_table[si][ei];
                writeln!(
                    w,
                    "{},{:.2},{:.2},{},{:.4},{:.2},{:.2},{:.3},{:.3},{:.3},{}",
                    ms.id,
                    ms.x_ref,
                    ms.y_ref,
                    ei,
                    em.hours_since_start,
                    f,
                    err_table[si][ei],
                    flux_to_ab_mag(f.max(1e-3), manifest.pixel_area_sr),
                    dx_table[si][ei],
                    dy_table[si][ei],
                    clean_table[si][ei] as u8
                )?;
            }
        }
        w.flush()?;
    }

    let packets_path = analysis_dir.join("proof_packets.json");
    fs::write(
        &packets_path,
        serde_json::to_string_pretty(&packets).unwrap(),
    )?;

    let archive_bytes_total = archive.compute_archive_bytes();
    let compression_ratio = if archive_bytes_total > 0 {
        ((manifest.raw_bytes_ingested_total as f64 / archive_bytes_total as f64) * 10.0).round()
            / 10.0
    } else {
        0.0
    };

    let summary = TimeSeriesSummary {
        archive_dir: archive.root().display().to_string(),
        aperture_used: cfg.aperture.as_str().to_string(),
        epochs_processed: n_epochs,
        epochs_newly_ingested: 0,
        epochs_skipped_duplicate: 0,
        time_span_hours: manifest.time_span_hours(),
        filter: manifest.filter.clone(),
        raw_bytes_streamed: manifest.raw_bytes_ingested_total,
        archive_bytes_total,
        compression_ratio,
        master_stars_monitored: n_stars,
        median_quiet_rms_pct,
        variable_candidates_found,
        proof_packets_saved: packets.len(),
        elapsed_sec: (t0.elapsed().as_secs_f64() * 100.0).round() / 100.0,
        epochs: epoch_metas,
    };
    fs::write(
        analysis_dir.join("run_summary.json"),
        serde_json::to_string_pretty(&summary).unwrap(),
    )?;

    Ok((summary, packets))
}

fn source_obs_id(src: &str) -> String {
    let trimmed = src.split('?').next().unwrap_or(src);
    let fname = trimmed.rsplit('/').next().unwrap_or(trimmed);
    Path::new(fname)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .to_string()
}

fn normalize_epoch_chronology(manifest: &mut ArchiveManifest) {
    manifest
        .epochs
        .sort_by(|a, b| a.start_time.cmp(&b.start_time));
    let t0 = manifest
        .epochs
        .first()
        .and_then(|e| parse_iso_utc_seconds(&e.start_time));
    for (i, ep) in manifest.epochs.iter_mut().enumerate() {
        ep.hours_since_start = match (t0, parse_iso_utc_seconds(&ep.start_time)) {
            (Some(s0), Some(s)) => ((s - s0) / 3600.0 * 10000.0).round() / 10000.0,
            _ => i as f64 * 0.1,
        };
    }
}

fn compute_differential_zeropoint(
    catalog: &[ArchiveStar],
    recs: &[RawStarEpoch],
    ap: ApertureChoice,
) -> f32 {
    let mut ratios = Vec::with_capacity(catalog.len());
    for (star, r) in catalog.iter().zip(recs.iter()) {
        let f_obs = r.flux(ap);
        let f_ref = star.ref_flux(ap);
        if r.dq_clean()
            && r.in_bounds()
            && f_obs > 0.0
            && f_ref > 0.0
            && star.ref_snr >= 40.0
            && !star.is_extended
        {
            ratios.push(f_ref / f_obs);
        }
    }
    if ratios.len() >= 20 {
        let mid = ratios.len() / 2;
        let (_, m, _) = ratios.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
        (*m).clamp(0.85, 1.15)
    } else {
        1.0
    }
}

fn materialize_source(src: &str, tmp_dir: &Path, idx: usize) -> io::Result<(PathBuf, bool, u64)> {
    if src.starts_with("http://") || src.starts_with("https://") {
        let out_path = tmp_dir.join(format!("epoch_{idx:04}.asdf"));
        let status = Command::new("curl")
            .args(["-fL", "-s", "-S", "-o"])
            .arg(&out_path)
            .arg(src)
            .status()?;
        if !status.success() {
            return Err(io::Error::other(format!("curl failed downloading {src}")));
        }
        let sz = fs::metadata(&out_path)?.len();
        Ok((out_path, true, sz))
    } else {
        let p = PathBuf::from(src);
        let sz = fs::metadata(&p)?.len();
        Ok((p, false, sz))
    }
}

fn preprocess_l2_frame(img: &AsdfScienceImage) -> (Vec<f32>, Vec<u8>, f32) {
    let n = img.width * img.height;
    let mut clean = vec![0.0f32; n];
    let mut valid = vec![0u8; n];
    let mut sample = Vec::with_capacity(n / 64 + 1);

    for i in 0..n {
        let v = img.data[i];
        let dq_ok = img.dq.as_ref().is_none_or(|dq| (dq[i] & 0x0000_0003) == 0);
        if v.is_finite() && dq_ok {
            clean[i] = v;
            valid[i] = 1;
            if (i & 63) == 0 {
                sample.push(v);
            }
        }
    }
    let bg = if sample.is_empty() {
        0.0
    } else {
        let p40 = (sample.len() * 40) / 100;
        let (_, m, _) = sample.select_nth_unstable_by(p40, |a, b| a.total_cmp(b));
        *m
    };
    (clean, valid, bg)
}

/// Aligns Epoch `k` to the master catalog via coarse offset voting followed by
/// 2-stage iteratively sigma-clipped 6-parameter 2D affine least-squares fitting.
fn align_epoch_affine(
    clean: &[f32],
    err: Option<&[f32]>,
    w: usize,
    h: usize,
    catalog: &[ArchiveStar],
) -> (Affine2D, f64, usize) {
    let cfg = LinearDetectConfig {
        k_sigma: 22.0,
        deblend_passes: 1,
        ..Default::default()
    };
    let det = detect_stars_linear(clean, err, None, None, w, h, cfg);
    let mut bright_k = det.stars;
    bright_k.sort_unstable_by(|a, b| b.snr.total_cmp(&a.snr));
    bright_k.truncate(600);

    let bright_0: Vec<&ArchiveStar> = catalog.iter().take(600).collect();

    const MAX_SHIFT: isize = 64;
    const SPAN: usize = (MAX_SHIFT * 2 + 1) as usize;
    let mut votes = vec![0u32; SPAN * SPAN];
    for sk in &bright_k {
        for s0 in &bright_0 {
            let dx = (sk.x - s0.x_ref).round() as isize;
            let dy = (sk.y - s0.y_ref).round() as isize;
            if dx.abs() <= MAX_SHIFT && dy.abs() <= MAX_SHIFT {
                votes[(dy + MAX_SHIFT) as usize * SPAN + (dx + MAX_SHIFT) as usize] += 1;
            }
        }
    }

    let mut best_cnt = 0u32;
    let mut best_dx = 0.0f64;
    let mut best_dy = 0.0f64;
    for by in 0..SPAN {
        for bx in 0..SPAN {
            let c = votes[by * SPAN + bx];
            if c > best_cnt {
                best_cnt = c;
                best_dx = (bx as isize - MAX_SHIFT) as f64;
                best_dy = (by as isize - MAX_SHIFT) as f64;
            }
        }
    }

    let mut affine = Affine2D {
        a0: best_dx,
        a1: 1.0,
        a2: 0.0,
        b0: best_dy,
        b1: 0.0,
        b2: 1.0,
    };

    let cell = 16usize;
    let gcols = w.div_ceil(cell) + 1;
    let grows = h.div_ceil(cell) + 1;
    let mut grid: Vec<Vec<usize>> = vec![Vec::new(); gcols * grows];
    for (i, sk) in bright_k.iter().enumerate() {
        let gx = (sk.x.max(0.0) as usize / cell).min(gcols - 1);
        let gy = (sk.y.max(0.0) as usize / cell).min(grows - 1);
        grid[gy * gcols + gx].push(i);
    }

    let mut last_rms = 1.0f64;
    let mut last_n = 0usize;
    for &radius in &[2.5f64, 0.8f64] {
        let r2 = radius * radius;
        let mut pairs = Vec::with_capacity(bright_0.len());
        for s0 in &bright_0 {
            let (px, py) = affine.apply(s0.x_ref, s0.y_ref);
            if px < 0.0 || py < 0.0 || px >= w as f64 || py >= h as f64 {
                continue;
            }
            let gx = (px as usize / cell).min(gcols - 1);
            let gy = (py as usize / cell).min(grows - 1);
            let mut best: Option<(usize, f64)> = None;
            for ny in gy.saturating_sub(1)..=(gy + 1).min(grows - 1) {
                for nx in gx.saturating_sub(1)..=(gx + 1).min(gcols - 1) {
                    for &ki in &grid[ny * gcols + nx] {
                        let d2 = (bright_k[ki].x - px).powi(2) + (bright_k[ki].y - py).powi(2);
                        if d2 <= r2 && best.is_none_or(|(_, bd)| d2 < bd) {
                            best = Some((ki, d2));
                        }
                    }
                }
            }
            if let Some((ki, _)) = best {
                pairs.push(((s0.x_ref, s0.y_ref), (bright_k[ki].x, bright_k[ki].y)));
            }
        }
        if let Some(fitted) = Affine2D::fit(&pairs) {
            affine = fitted;
            let mut sq = 0.0f64;
            for &((x, y), (xp, yp)) in &pairs {
                let (px, py) = affine.apply(x, y);
                sq += (px - xp).powi(2) + (py - yp).powi(2);
            }
            last_rms = (sq / pairs.len() as f64).sqrt();
            last_n = pairs.len();
        }
    }

    (affine, last_rms, last_n)
}

#[inline]
fn subpixel_circle_frac(dxf: f64, dyf: f64, r: f64) -> f64 {
    let dist = dxf.hypot(dyf);
    if dist + 0.7072 <= r {
        return 1.0;
    }
    if dist - 0.7072 >= r {
        return 0.0;
    }
    let r2 = r * r;
    let mut inside = 0u32;
    for sub_y in 0..4 {
        let py = dyf - 0.375 + sub_y as f64 * 0.25;
        for sub_x in 0..4 {
            let px = dxf - 0.375 + sub_x as f64 * 0.25;
            if px * px + py * py <= r2 {
                inside += 1;
            }
        }
    }
    inside as f64 / 16.0
}

/// Fused multi-aperture sub-pixel circular photometry (`r = 1.5, 2.5, 3.5 px`) +
/// optional bilinearly-aligned `15 x 15` postage-stamp extraction for archive storage.
#[allow(clippy::too_many_arguments)]
fn extract_multi_aperture_epoch(
    clean: &[f32],
    valid: &[u8],
    err: Option<&[f32]>,
    dq: Option<&[u32]>,
    w: usize,
    h: usize,
    bg_fallback: f32,
    catalog: &[ArchiveStar],
    affine: Affine2D,
    extract_stamps: bool,
) -> (Vec<RawStarEpoch>, Vec<Vec<f32>>) {
    let mut obs = Vec::with_capacity(catalog.len());
    let mut stamps = if extract_stamps {
        Vec::with_capacity(catalog.len())
    } else {
        Vec::new()
    };
    let mut ann_vals = Vec::with_capacity(96);

    for ms in catalog {
        let (tx, ty) = affine.apply(ms.x_ref, ms.y_ref);
        let cx = tx.round() as isize;
        let cy = ty.round() as isize;

        let margin = STAMP_HALF as isize + 3;
        if cx < margin || cy < margin || (cx + margin) as usize >= w || (cy + margin) as usize >= h
        {
            obs.push(RawStarEpoch::default());
            if extract_stamps {
                stamps.push(vec![0.0f32; STAMP_SIZE * STAMP_SIZE]);
            }
            continue;
        }

        // Local sky annulus (`r in [5.5, 8.0] px`, 40th percentile).
        ann_vals.clear();
        for dy in -8isize..=8 {
            let sy = (cy + dy) as usize;
            let row = sy * w;
            for dx in -8isize..=8 {
                let r2 = (dx * dx + dy * dy) as f64;
                if (30.25..=64.0).contains(&r2) {
                    let sx = (cx + dx) as usize;
                    if valid[row + sx] != 0 {
                        ann_vals.push(clean[row + sx]);
                    }
                }
            }
        }
        let local_bg = if ann_vals.len() >= 10 {
            let p40 = (ann_vals.len() * 40) / 100;
            let (_, m, _) = ann_vals.select_nth_unstable_by(p40, |a, b| a.total_cmp(b));
            *m
        } else {
            bg_fallback
        };

        let mut dq_clean = true;
        let mut dq_or = 0u32;
        let mut flux_15 = 0.0f64;
        let mut flux_25 = 0.0f64;
        let mut flux_35 = 0.0f64;
        let mut var_25 = 0.0f64;
        let mut sum_w = 0.0f64;
        let mut sum_dx = 0.0f64;
        let mut sum_dy = 0.0f64;

        for dy in -4isize..=4 {
            let sy = (cy + dy) as usize;
            let row = sy * w;
            for dx in -4isize..=4 {
                let sx = (cx + dx) as usize;
                let idx = row + sx;
                let dxf = sx as f64 - tx;
                let dyf = sy as f64 - ty;
                let dist = dxf.hypot(dyf);

                let f35 = subpixel_circle_frac(dxf, dyf, 3.5);
                if f35 <= 0.0 {
                    continue;
                }
                let f25 = if dist - 0.7072 < 2.5 {
                    subpixel_circle_frac(dxf, dyf, 2.5)
                } else {
                    0.0
                };
                let f15 = if dist - 0.7072 < 1.5 {
                    subpixel_circle_frac(dxf, dyf, 1.5)
                } else {
                    0.0
                };

                if let Some(d) = dq {
                    if dist <= 2.5 {
                        dq_or |= d[idx];
                    }
                }
                if valid[idx] == 0 || dq.is_some_and(|d| (d[idx] & 0x0000_0003) != 0) {
                    if dist <= 1.8 {
                        dq_clean = false;
                    }
                    continue;
                }

                let net = (clean[idx] - local_bg) as f64;
                let sig = err
                    .map(|e| {
                        if e[idx].is_finite() && e[idx] > 0.0 {
                            e[idx] as f64
                        } else {
                            1.0
                        }
                    })
                    .unwrap_or(1.0);

                flux_15 += f15 * net;
                flux_25 += f25 * net;
                flux_35 += f35 * net;
                var_25 += f25 * f25 * sig * sig;

                if dist <= 1.8 {
                    let wt = net.max(0.0);
                    sum_w += wt;
                    sum_dx += wt * dxf;
                    sum_dy += wt * dyf;
                }
            }
        }

        let dx_cent = if sum_w > 0.0 {
            (sum_dx / sum_w).clamp(-1.5, 1.5)
        } else {
            0.0
        };
        let dy_cent = if sum_w > 0.0 {
            (sum_dy / sum_w).clamp(-1.5, 1.5)
        } else {
            0.0
        };

        let mut flags = RawStarEpoch::FLAG_IN_BOUNDS;
        if dq_clean {
            flags |= RawStarEpoch::FLAG_DQ_CLEAN;
        }

        obs.push(RawStarEpoch {
            flux_r15: flux_15 as f32,
            flux_r25: flux_25 as f32,
            flux_r35: flux_35 as f32,
            flux_err: var_25.sqrt() as f32,
            sky_bg: local_bg,
            dx_px: dx_cent as f32,
            dy_px: dy_cent as f32,
            dq_flags: dq_or,
            flags,
        });

        if extract_stamps {
            let mut stamp = vec![0.0f32; STAMP_SIZE * STAMP_SIZE];
            for dy in -(STAMP_HALF as isize)..=(STAMP_HALF as isize) {
                let fy = ty + dy as f64;
                let y0 = fy.floor() as usize;
                let tyf = (fy - y0 as f64) as f32;
                for dx in -(STAMP_HALF as isize)..=(STAMP_HALF as isize) {
                    let fx = tx + dx as f64;
                    let x0 = fx.floor() as usize;
                    let txf = (fx - x0 as f64) as f32;

                    let i00 = y0 * w + x0;
                    let i10 = i00 + 1;
                    let i01 = i00 + w;
                    let i11 = i01 + 1;

                    let v =
                        if valid[i00] != 0 && valid[i10] != 0 && valid[i01] != 0 && valid[i11] != 0
                        {
                            let top = clean[i00] + (clean[i10] - clean[i00]) * txf;
                            let bot = clean[i01] + (clean[i11] - clean[i01]) * txf;
                            top + (bot - top) * tyf - local_bg
                        } else {
                            0.0
                        };
                    let pi = (dy + STAMP_HALF as isize) as usize * STAMP_SIZE
                        + (dx + STAMP_HALF as isize) as usize;
                    stamp[pi] = v;
                }
            }
            stamps.push(stamp);
        }
    }

    (obs, stamps)
}

#[inline]
fn flux_to_ab_mag(flux_mjy_sr: f32, pixel_sr: f64) -> f32 {
    let jy = (flux_mjy_sr.max(1e-4) as f64) * 1e6 * pixel_sr;
    (-2.5 * jy.log10() + 8.9000656) as f32
}

fn parse_iso_utc_seconds(s: &str) -> Option<f64> {
    let (date_part, time_part) = s.split_once('T')?;
    let mut dp = date_part.split('-');
    let year: i64 = dp.next()?.parse().ok()?;
    let month: i64 = dp.next()?.parse().ok()?;
    let day: i64 = dp.next()?.parse().ok()?;

    let time_clean = time_part.trim_end_matches('Z');
    let mut tp = time_clean.split(':');
    let hour: f64 = tp.next()?.parse().ok()?;
    let min: f64 = tp.next()?.parse().ok()?;
    let sec: f64 = tp.next()?.parse().ok()?;

    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;

    Some(days as f64 * 86400.0 + hour * 3600.0 + min * 60.0 + sec)
}
