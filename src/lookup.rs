use crate::archive::{ApertureChoice, ArchiveStar, RawStarEpoch, RomanArchive};
use crate::planet::{analyze_light_curve, PlanetAnalysis};
use crate::registry::{
    classify_host_star, classify_novelty, compute_sky_coords_3d, format_candidate_id,
    format_sexagesimal_j2000, parse_coordinate_query, query_catalogs_for_coord,
    resolve_external_id, CandidateRegistry, CandidateRegistryEntry, GaiaMatch, SkyCoords3D,
    TwoMassMatch, VsxMatch,
};
use crate::timeseries::{
    classify_proof_signal, compute_differential_zeropoint, compute_empirical_noise_bins,
    compute_empirical_noise_bins_from_epoch_records, compute_star_curve_stats_with_hours,
    estimate_robust_baseline_flux, lookup_empirical_sys_floor, reanalyze_archive,
    symmetric_median_f32, ComparisonStarCurve, EmpiricalNoiseBin, ProofPacket, ReanalyzeConfig,
    TimeSeriesSummary, MIN_EMPIRICAL_NOISE_BIN_STARS,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::Instant;

/// Options controlling how `lookup_object` resolves identifiers and enriches catalog metadata.
#[derive(Debug, Clone)]
pub struct LookupConfig {
    /// Cone-search radius in arcseconds when matching by coordinates or resolved external ID.
    pub radius_arcsec: f64,
    /// Primary aperture used for planet/variability analysis (`r15`, `r25`, or `r35`).
    pub aperture: ApertureChoice,
    /// Allow online resolution of external Gaia/VSX IDs not yet present in local registries.
    pub allow_online_resolve: bool,
    /// Query Gaia DR3 / 2MASS / VSX live if the matched star is not in a local `candidate_registry.json`.
    pub enrich_online: bool,
    /// Fetch live multi-survey RGB sky cutouts (CDS HiPS2FITS: Pan-STARRS, 2MASS IR, DSS2) on demand
    /// and embed them as inline data URIs (0 bytes stored in the archive database).
    pub fetch_rgb_cutouts: bool,
    /// Extract a native `0.11"/px` Roman Space Telescope cutout directly from the archive's raw
    /// reference L2 `.asdf` science frame (cached under `<archive>/raw/`).
    pub roman_native_cutout: bool,
    /// Optional 3-filter raw Roman `.asdf` frames `[blue, green, red]` (local paths or S3 URLs)
    /// to synthesize a native `0.11"/px` Lupton `asinh` Roman Space Telescope RGB composite.
    pub roman_rgb_sources: Option<[String; 3]>,
    /// Optional separate `RCI1` tiled high-res image database directory (`<dir>/<obs_id>.rci1`).
    pub image_db_dir: Option<PathBuf>,
}

impl Default for LookupConfig {
    fn default() -> Self {
        Self {
            radius_arcsec: 2.0,
            aperture: ApertureChoice::R25,
            allow_online_resolve: true,
            enrich_online: false,
            fetch_rgb_cutouts: false,
            roman_native_cutout: false,
            roman_rgb_sources: None,
            image_db_dir: None,
        }
    }
}

/// On-demand RGB sky cutout fetched live from CDS HiPS2FITS (zero local database storage).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkyCutout {
    pub survey: String,
    pub band_info: String,
    pub fov_arcsec: f64,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_uri: Option<String>,
}

/// Complete multi-aperture photometric measurement for one epoch of a looked-up star.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LookupEpochPoint {
    pub epoch_idx: usize,
    pub obs_id: String,
    pub start_time: String,
    pub hours: f64,
    pub align_rms_px: f64,
    pub rel_flux_r15: f32,
    pub rel_flux_r25: f32,
    pub rel_flux_r35: f32,
    pub rel_err_r25: f32,
    pub raw_flux_r25: f32,
    pub ab_mag_r25: f32,
    pub dx_px: f32,
    pub dy_px: f32,
    pub sky_bg: f32,
    pub dq_clean_r15: bool,
    pub dq_clean_r25: bool,
    pub dq_clean_r35: bool,
    /// Primary requested aperture's normalized flux, uncertainty, AB magnitude, and DQ cleanliness (always populated, including PSF/DIA!).
    pub rel_flux_primary: f32,
    pub rel_err_primary: f32,
    #[serde(default)]
    pub ab_mag_primary: f32,
    pub dq_clean_primary: bool,
}

/// Complete, self-contained science dossier for a single looked-up Roman star.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectDossier {
    pub query: String,
    pub aperture_used: String,
    pub matched_by: String,
    pub match_sep_arcsec: f64,
    pub lookup_elapsed_ms: f64,
    pub archive_dir: String,
    pub catalog_digest: String,
    pub snapshot_digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detector: Option<String>,
    pub star_id: usize,
    pub candidate_id: String,
    pub j2000_coord: String,
    pub x_ref: f64,
    pub y_ref: f64,
    pub ra_deg: f64,
    pub dec_deg: f64,
    pub coords_3d: SkyCoords3D,
    pub fwhm_px: f32,
    pub sharpness: f32,
    pub roundness: f32,
    pub is_extended: bool,
    pub median_ab_mag: f32,
    pub amplitude_mag: f32,
    pub von_neumann_eta: f32,
    pub var_chi2_red: f32,
    pub centroid_rms_px: f32,
    pub event_centroid_shift_px: f32,
    pub classification: String,
    pub vetting_status: String,
    pub novelty_status: String,
    pub host_classification: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gaia_dr3: Option<GaiaMatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub two_mass: Option<TwoMassMatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vsx: Option<VsxMatch>,
    pub epochs_count: usize,
    pub time_span_hours: f64,
    pub planet_analysis: PlanetAnalysis,
    pub light_curve: Vec<LookupEpochPoint>,
    pub comparison_stars: Vec<ComparisonStarCurve>,
    pub stamp_size: usize,
    pub stamp_ref: Vec<f32>,
    pub stamp_min: Vec<f32>,
    pub stamp_max: Vec<f32>,
    pub stamp_diff: Vec<f32>,
    /// Chronological per-epoch isolated single-star pixel cutouts (neighbors stripped via radial mask)
    /// when `RCS1` epoch stamp cubes are archived, used to drive the looping pixel timeline player.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub epoch_stamps: Vec<Vec<f32>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sky_cutouts: Vec<SkyCutout>,
}

/// Recursively discovers all valid `RomanArchive` directories under `paths` (supports direct
/// archive directories, flat parent folders, and nested `contributions/<sector>/<handle>/` trees).
pub fn discover_archives(paths: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for root in paths {
        if !root.exists() {
            continue;
        }
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            if dir.join("manifest.json").exists() {
                found.push(dir);
                continue;
            }
            if !dir.is_dir() {
                continue;
            }
            if let Ok(rd) = fs::read_dir(&dir) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    if !p.is_dir() {
                        continue;
                    }
                    let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                    if name.starts_with('.')
                        || name.starts_with("_stream_tmp_")
                        || name.starts_with("tmp_")
                        || name == "raw"
                        || name == "target"
                    {
                        continue;
                    }
                    stack.push(p);
                }
            }
        }
    }
    found.sort();
    found.dedup();
    if found.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "No Roman archives (containing manifest.json) found in the specified path(s)",
        ));
    }
    Ok(found)
}

struct MatchedTarget {
    archive_path: PathBuf,
    star_id: usize,
    matched_by: String,
    match_sep_arcsec: f64,
    reg_entry: Option<CandidateRegistryEntry>,
    resolved_gaia: Option<GaiaMatch>,
    resolved_vsx: Option<VsxMatch>,
}

fn normalize_id_token(s: &str) -> String {
    s.trim()
        .to_ascii_lowercase()
        .replace("gaia dr3", "")
        .replace("gaiadr3", "")
        .replace([' ', '_', '-'], "")
}

/// Resolves any official ID, candidate ID, coordinate pair, or local star ID against one or more
/// condensed `RomanArchive` directories and extracts a complete multi-aperture science dossier.
pub fn lookup_object(
    archive_paths: &[PathBuf],
    query: &str,
    cfg: &LookupConfig,
) -> io::Result<ObjectDossier> {
    let t0 = Instant::now();
    let archives = discover_archives(archive_paths)?;
    let q_trim = query.trim();
    if q_trim.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Lookup query must not be empty",
        ));
    }

    let matched = resolve_in_archives(&archives, q_trim, cfg)?;
    let hydrated_arc_path = crate::blob::hydrate_shard_to_cache(
        &matched.archive_path,
        std::path::Path::new("out/blob_cache"),
        cfg.allow_online_resolve,
    )?;
    let arc = RomanArchive::open_existing(&hydrated_arc_path)?;
    let manifest = arc.load_manifest()?;

    // Fast random-access lookup of the single target star (avoids full-catalog decode on RCC1).
    let star = arc.find_star_by_id(matched.star_id)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "Star #{} not found in catalog of {}",
                matched.star_id,
                matched.archive_path.display()
            ),
        )
    })?;
    let star_idx = star.id;

    let ra_deg = star.ra_deg.unwrap_or(0.0);
    let dec_deg = star.dec_deg.unwrap_or(0.0);
    let candidate_id = format_candidate_id(ra_deg, dec_deg);
    let j2000_coord = format_sexagesimal_j2000(ra_deg, dec_deg);

    // Load ProofPacket ONLY if it matches star ID, requested aperture, AND non-empty catalog & snapshot digests!
    let existing_packet: Option<ProofPacket> = {
        let pp_path = arc.analysis_dir().join("proof_packets.json");
        fs::read(&pp_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Vec<ProofPacket>>(&b).ok())
            .and_then(|list| {
                list.into_iter().find(|p| {
                    let cat_ok = manifest.catalog_digest.is_empty()
                        || (!p.catalog_digest.is_empty()
                            && p.catalog_digest == manifest.catalog_digest);
                    let snap_ok = manifest.snapshot_digest.is_empty()
                        || (!p.snapshot_digest.is_empty()
                            && p.snapshot_digest == manifest.snapshot_digest);
                    p.star_id == star.id
                        && p.aperture_used.eq_ignore_ascii_case(cfg.aperture.as_str())
                        && cat_ok
                        && snap_ok
                })
            })
    };

    // Load local registry metadata ONLY if its catalog_digest is non-empty and matches the archive's catalog!
    let reg_entry = matched.reg_entry.or_else(|| {
        let reg_path = arc.analysis_dir().join("candidate_registry.json");
        fs::read(&reg_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<CandidateRegistry>(&b).ok())
            .filter(|r| {
                manifest.catalog_digest.is_empty()
                    || (!r.catalog_digest.is_empty() && r.catalog_digest == manifest.catalog_digest)
            })
            .and_then(|r| r.entries.into_iter().find(|e| e.star_id == star.id))
    });

    // Extract multi-aperture light curve: use O(1) star-major `timeseries.rcts1` when available,
    // otherwise fall back to epoch-major `epochs/*.rce2.lz4`.
    let accepted_epochs: Vec<_> = manifest
        .epochs
        .iter()
        .filter(|e| e.alignment_accepted)
        .collect();

    let sr_per_px = if manifest.pixel_area_sr > 0.0 {
        manifest.pixel_area_sr
    } else {
        (manifest.pixel_scale_arcsec / 206_264.806_247).powi(2)
    };
    let to_ab_mag = |flux_mjy_sr: f32| -> f32 {
        let jy = (flux_mjy_sr as f64) * 1e6 * sr_per_px;
        if jy > 1e-12 {
            ((-2.5 * (jy / 3631.0).log10()) * 100.0).round() as f32 / 100.0
        } else {
            99.0
        }
    };

    let mut light_curve = Vec::with_capacity(accepted_epochs.len());
    let mut hours_vec = Vec::with_capacity(accepted_epochs.len());
    let mut rel_primary = Vec::with_capacity(accepted_epochs.len());
    let mut err_primary = Vec::with_capacity(accepted_epochs.len());
    let mut clean_primary = Vec::with_capacity(accepted_epochs.len());
    let mut raw_primary_all = Vec::with_capacity(accepted_epochs.len());
    let mut err_primary_all = Vec::with_capacity(accepted_epochs.len());
    let mut dx_all = Vec::with_capacity(accepted_epochs.len());
    let mut dy_all = Vec::with_capacity(accepted_epochs.len());
    let mut dx_clean = Vec::new();
    let mut dy_clean = Vec::new();
    let mut mags_clean = Vec::new();
    let med_r25: f32;
    let mut zp_ap_master: f32 = 1.0;
    let eff_sys_floor_primary: f32;
    let mut rcts_reader_opt: Option<crate::tsdb::RctsReader> = None;
    let mut epoch_records: Vec<Vec<RawStarEpoch>> = Vec::new();
    let cached_empirical_bins: Vec<EmpiricalNoiseBin> =
        fs::read(arc.analysis_dir().join("run_summary.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<TimeSeriesSummary>(&b).ok())
            .filter(|s| {
                s.aperture_used.eq_ignore_ascii_case(cfg.aperture.as_str())
                    && (manifest.catalog_digest.is_empty()
                        || (!s.catalog_digest.is_empty()
                            && s.catalog_digest == manifest.catalog_digest))
                    && (manifest.snapshot_digest.is_empty()
                        || (!s.snapshot_digest.is_empty()
                            && s.snapshot_digest == manifest.snapshot_digest))
            })
            .map(|s| s.empirical_noise_bins)
            .unwrap_or_default();
    let zp_r25: Vec<f64> = accepted_epochs
        .iter()
        .map(|e| {
            if e.zeropoint_r25_est.is_finite() && e.zeropoint_r25_est > 0.1 {
                e.zeropoint_r25_est
            } else {
                1.0
            }
        })
        .collect();

    // P0.7 FIX: When PSF or DIA is requested, load directly from epoch RCE2/RCE3 records (when present)
    // so the dossier uses the exact same PSF/DIA estimator & identical-estimator zeropoint as `reanalyze_archive`!
    let has_raw_epochs = accepted_epochs
        .first()
        .is_some_and(|e| arc.root().join(&e.epoch_file).exists());
    let prefer_epochs_for_psf_dia =
        matches!(cfg.aperture, ApertureChoice::Psf | ApertureChoice::Dia) && has_raw_epochs;
    let rcts_path = arc.root().join("timeseries.rcts1");
    let use_rcts =
        !prefer_epochs_for_psf_dia && crate::tsdb::rcts1_matches_manifest(&arc, &manifest);

    // P1 #1 (`det-v10`): When no cached `proof_packets.json` exists for this star AND raw epoch
    // records are on disk, run read-only authoritative `reanalyze_archive` with
    // `force_include_star_id = Some(star.id)` so uncached lookup executes the exact archive-wide
    // systematic, comparison-star, local-pair, PSF, DIA, and empirical-noise vetting pipeline
    // instead of resurrecting vetoed artifacts as `PASS / NOVEL_CANDIDATE`!
    let mut existing_packet = existing_packet;
    let mut authoritative_empirical_bins = cached_empirical_bins.clone();
    if existing_packet.is_none() && has_raw_epochs && accepted_epochs.len() >= 2 {
        let re_cfg = ReanalyzeConfig {
            aperture: cfg.aperture,
            top_candidates: 12,
            write_outputs: false,
            force_include_star_id: Some(star.id),
            ..Default::default()
        };
        if let Ok((sum, pkts)) = reanalyze_archive(&arc, &re_cfg) {
            if authoritative_empirical_bins.is_empty() {
                authoritative_empirical_bins = sum.empirical_noise_bins;
            }
            existing_packet = pkts.into_iter().find(|p| p.star_id == star.id);
        }
    }

    if use_rcts {
        let mut rdr = crate::tsdb::RctsReader::open(&rcts_path)?;
        // P1 #2 (`det-v10`): RCTS1 stores `rel_err_r25 = hypot(formal_frac, 0.006)`. Recover the
        // formal error component before applying `eff_sys_floor_primary` so the systematic floor
        // is NEVER double-counted, and recompute missing empirical bins directly from RCTS1 when
        // `run_summary.json` is absent!
        let recover_rcts1_formal = |rel_err_with_floor: f32| -> f32 {
            let e2 = (rel_err_with_floor as f64).powi(2);
            let f2 = 0.006_f64 * 0.006_f64;
            (e2 - f2).max(0.0).sqrt() as f32
        };
        let rcts_emp_bins: Vec<EmpiricalNoiseBin> = if !authoritative_empirical_bins.is_empty() {
            authoritative_empirical_bins.clone()
        } else if rdr.star_count >= MIN_EMPIRICAL_NOISE_BIN_STARS && rdr.epoch_count >= 4 {
            let min_clean = (rdr.epoch_count * 3 / 4).max(2);
            let mut samples = Vec::with_capacity(rdr.star_count);
            for si in 0..rdr.star_count {
                let Ok(sts) = rdr.load_star(si) else {
                    continue;
                };
                if !sts.base_flux_r25.is_finite() || sts.base_flux_r25 <= 0.0 {
                    continue;
                }
                let mut rels = Vec::with_capacity(sts.points.len());
                let mut ferrs = Vec::with_capacity(sts.points.len());
                for pt in &sts.points {
                    if pt.dq_clean_r25 && pt.rel_r25.is_finite() && pt.rel_r25 > 0.0 {
                        rels.push(pt.rel_r25);
                        ferrs.push(recover_rcts1_formal(pt.rel_err_r25));
                    }
                }
                if rels.len() < min_clean || ferrs.is_empty() {
                    continue;
                }
                rels.sort_by(|a, b| a.total_cmp(b));
                ferrs.sort_by(|a, b| a.total_cmp(b));
                let med_r = symmetric_median_f32(&rels);
                let mut devs: Vec<f32> = rels.iter().map(|&r| (r - med_r).abs()).collect();
                devs.sort_by(|a, b| a.total_cmp(b));
                let robust_rms = 1.4826 * symmetric_median_f32(&devs);
                let med_formal = symmetric_median_f32(&ferrs);
                let med_mag = crate::timeseries::flux_to_ab_mag(sts.base_flux_r25, sr_per_px);
                samples.push((med_mag, robust_rms, med_formal));
            }
            compute_empirical_noise_bins(&samples, 0.006)
        } else {
            Vec::new()
        };

        let ts = rdr.load_star(star_idx)?;
        med_r25 = ts.base_flux_r25.max(1e-6);
        let med_mag_rcts = crate::timeseries::flux_to_ab_mag(med_r25, sr_per_px);
        eff_sys_floor_primary = lookup_empirical_sys_floor(&rcts_emp_bins, med_mag_rcts, 0.006);
        for (ei, pt) in ts.points.iter().enumerate() {
            let ep_meta = accepted_epochs.get(ei);
            let raw25 = pt.rel_r25 * med_r25;
            let ab_mag = to_ab_mag(raw25);
            let formal_r25 = recover_rcts1_formal(pt.rel_err_r25);
            let (p_rel, formal_pri, p_clean) = match cfg.aperture {
                ApertureChoice::R15 => (pt.rel_r15, formal_r25, pt.dq_clean_r15),
                ApertureChoice::R25 => (pt.rel_r25, formal_r25, pt.dq_clean_r25),
                ApertureChoice::R35 => (pt.rel_r35, formal_r25, pt.dq_clean_r35),
                ApertureChoice::Psf => (
                    (0.65 * pt.rel_r15 + 0.35 * pt.rel_r25),
                    formal_r25 * 0.85,
                    pt.dq_clean_r15 && pt.dq_clean_r25,
                ),
                ApertureChoice::Dia => (
                    (pt.rel_r15 - 0.15 * (pt.rel_r35 - pt.rel_r25)).max(0.01),
                    formal_r25 * 0.9,
                    pt.dq_clean_r15 && pt.dq_clean_r35,
                ),
            };
            let rel_e25_cal = formal_r25.hypot(eff_sys_floor_primary).max(1e-6);
            let p_err = formal_pri.hypot(eff_sys_floor_primary).max(1e-6);
            hours_vec.push(pt.hours);
            rel_primary.push(p_rel);
            err_primary.push(p_err);
            clean_primary.push(p_clean);
            raw_primary_all.push(p_rel * med_r25);
            // Pass ONLY formal error here so `compute_star_curve_stats_with_hours` folds
            // `eff_sys_floor_primary` in exactly ONCE!
            err_primary_all.push(formal_pri * med_r25);
            dx_all.push(pt.dx_px);
            dy_all.push(pt.dy_px);
            if p_clean {
                dx_clean.push(pt.dx_px);
                dy_clean.push(pt.dy_px);
                if ab_mag < 90.0 {
                    mags_clean.push(ab_mag);
                }
            }
            let ab_mag_pri = to_ab_mag(p_rel * med_r25);
            light_curve.push(LookupEpochPoint {
                epoch_idx: ei,
                obs_id: ep_meta.map(|e| e.obs_id.clone()).unwrap_or_default(),
                start_time: ep_meta.map(|e| e.start_time.clone()).unwrap_or_default(),
                hours: (pt.hours * 10000.0).round() / 10000.0,
                align_rms_px: ((pt.align_rms_px as f64) * 1000.0).round() / 1000.0,
                rel_flux_r15: (pt.rel_r15 * 10000.0).round() / 10000.0,
                rel_flux_r25: (pt.rel_r25 * 10000.0).round() / 10000.0,
                rel_flux_r35: (pt.rel_r35 * 10000.0).round() / 10000.0,
                rel_err_r25: (rel_e25_cal * 10000.0).round() / 10000.0,
                raw_flux_r25: (raw25 * 1000.0).round() / 1000.0,
                ab_mag_r25: ab_mag,
                dx_px: (pt.dx_px * 1000.0).round() / 1000.0,
                dy_px: (pt.dy_px * 1000.0).round() / 1000.0,
                sky_bg: 0.0,
                dq_clean_r15: pt.dq_clean_r15,
                dq_clean_r25: pt.dq_clean_r25,
                dq_clean_r35: pt.dq_clean_r35,
                rel_flux_primary: (p_rel * 10000.0).round() / 10000.0,
                rel_err_primary: (p_err * 10000.0).round() / 10000.0,
                ab_mag_primary: ab_mag_pri,
                dq_clean_primary: p_clean,
            });
        }
        rcts_reader_opt = Some(rdr);
    } else {
        epoch_records.reserve(accepted_epochs.len());
        for ep in &accepted_epochs {
            epoch_records.push(arc.load_epoch_records(&ep.epoch_file)?);
        }

        // P0.7 FIX: Use the EXACT same `compute_differential_zeropoint` (full catalog SNR >= 40,
        // !is_extended, identical estimator) as `reanalyze_archive`!
        let full_catalog = arc.load_catalog()?;
        let master_idx = accepted_epochs
            .iter()
            .position(|e| e.obs_id == manifest.master_obs_id)
            .unwrap_or(0);
        let master_recs = &epoch_records[master_idx];
        let mut zp_ap = Vec::with_capacity(accepted_epochs.len());
        for (ei, recs) in epoch_records.iter().enumerate() {
            if ei == master_idx {
                zp_ap.push(1.0f32);
            } else {
                zp_ap.push(compute_differential_zeropoint(
                    &full_catalog,
                    Some(master_recs),
                    recs,
                    cfg.aperture,
                ));
            }
        }

        let mut raw_r15 = Vec::with_capacity(accepted_epochs.len());
        let mut raw_r25 = Vec::with_capacity(accepted_epochs.len());
        let mut raw_r35 = Vec::with_capacity(accepted_epochs.len());
        let mut err_r25 = Vec::with_capacity(accepted_epochs.len());
        let mut raw_primary = Vec::with_capacity(accepted_epochs.len());
        let mut err_primary_raw = Vec::with_capacity(accepted_epochs.len());
        let mut clean_r15_v = Vec::with_capacity(accepted_epochs.len());
        let mut clean_r25_v = Vec::with_capacity(accepted_epochs.len());
        let mut clean_r35_v = Vec::with_capacity(accepted_epochs.len());
        let mut clean_pri_v = Vec::with_capacity(accepted_epochs.len());
        for (ei, recs) in epoch_records.iter().enumerate() {
            let r = recs.get(star_idx).copied().unwrap_or_default();
            let zp = zp_r25[ei] as f32;
            let zp_p = zp_ap[ei];
            let f15 = r.flux_r15 * zp;
            let f25 = r.flux_r25 * zp;
            let f35 = r.flux_r35 * zp;
            let fp = r.flux(cfg.aperture) * zp_p;
            raw_r15.push(f15);
            raw_r25.push(f25);
            raw_r35.push(f35);
            err_r25.push(r.err_r25 * zp);
            raw_primary.push(fp);
            err_primary_raw.push(r.flux_err(cfg.aperture) * zp_p);
            clean_r15_v.push(r.dq_clean(ApertureChoice::R15) && f15.is_finite() && f15 > 0.0);
            clean_r25_v.push(r.dq_clean(ApertureChoice::R25) && f25.is_finite() && f25 > 0.0);
            clean_r35_v.push(r.dq_clean(ApertureChoice::R35) && f35.is_finite() && f35 > 0.0);
            clean_pri_v.push(r.dq_clean(cfg.aperture) && fp.is_finite() && fp > 0.0);
        }

        // Normalize strictly over DQ-clean positive samples with the EXACT shared baseline
        // estimator used by `reanalyze_archive` (Voronoi clock-time visit median + wide-eclipse
        // continuum guard + P1.2 sustained outburst floor guard) so cached & uncached lookups
        // agree 100% with `proof_packets.json`!
        let ep_hours: Vec<f64> = accepted_epochs
            .iter()
            .map(|e| e.hours_since_start)
            .collect();
        let zp_m_r25 = zp_r25.get(master_idx).copied().unwrap_or(1.0) as f32;
        let zp_m_ap = zp_ap.get(master_idx).copied().unwrap_or(1.0);
        zp_ap_master = zp_m_ap;
        let median_clean =
            |vals: &[f32], mask: &[bool], ref_anchor_raw: f32, fallback: f32| -> f32 {
                let anchor = if ref_anchor_raw.is_finite() && ref_anchor_raw > 0.0 {
                    Some(ref_anchor_raw)
                } else {
                    None
                };
                estimate_robust_baseline_flux(vals, mask, Some(&ep_hours), anchor)
                    .unwrap_or(fallback)
            };
        let med_r15 = median_clean(
            &raw_r15,
            &clean_r15_v,
            star.ref_flux_r15 * zp_m_r25,
            star.ref_flux_r15.max(1e-6),
        );
        med_r25 = median_clean(
            &raw_r25,
            &clean_r25_v,
            star.ref_flux_r25 * zp_m_r25,
            star.ref_flux_r25.max(1e-6),
        );
        let med_r35 = median_clean(
            &raw_r35,
            &clean_r35_v,
            star.ref_flux_r35 * zp_m_r25,
            star.ref_flux_r35.max(1e-6),
        );
        let primary_ref_anchor = star.ref_flux(cfg.aperture) * zp_m_ap;
        let med_primary = median_clean(
            &raw_primary,
            &clean_pri_v,
            primary_ref_anchor,
            star.ref_flux(cfg.aperture).max(1e-6),
        );
        let emp_bins = if !authoritative_empirical_bins.is_empty() {
            authoritative_empirical_bins.clone()
        } else {
            compute_empirical_noise_bins_from_epoch_records(
                &full_catalog,
                &epoch_records,
                &zp_ap,
                &ep_hours,
                master_idx,
                cfg.aperture,
                sr_per_px,
                0.006,
            )
        };
        let med_mag_pri = crate::timeseries::flux_to_ab_mag(med_primary, sr_per_px);
        eff_sys_floor_primary = lookup_empirical_sys_floor(&emp_bins, med_mag_pri, 0.006);
        let med_mag_r25 = crate::timeseries::flux_to_ab_mag(med_r25, sr_per_px);
        let eff_sys_floor_r25 = lookup_empirical_sys_floor(&emp_bins, med_mag_r25, 0.006);

        for (ei, ep) in accepted_epochs.iter().enumerate() {
            let r = epoch_records[ei].get(star_idx).copied().unwrap_or_default();
            let rel15 = (raw_r15[ei] / med_r15).clamp(0.0, 100.0);
            let rel25 = (raw_r25[ei] / med_r25).clamp(0.0, 100.0);
            let rel35 = (raw_r35[ei] / med_r35).clamp(0.0, 100.0);
            let rel_e25 = ((err_r25[ei] / med_r25).hypot(eff_sys_floor_r25)).max(1e-6);
            let ab_mag = to_ab_mag(raw_r25[ei]);
            let ab_mag_pri = to_ab_mag(raw_primary[ei]);

            let c15 = clean_r15_v[ei];
            let c25 = clean_r25_v[ei];
            let c35 = clean_r35_v[ei];

            let p_rel = (raw_primary[ei] / med_primary).clamp(0.0, 100.0);
            let p_err =
                ((err_primary_raw[ei] / med_primary).hypot(eff_sys_floor_primary)).max(1e-6);
            let p_clean = clean_pri_v[ei];

            hours_vec.push(ep.hours_since_start);
            rel_primary.push(p_rel);
            err_primary.push(p_err);
            clean_primary.push(p_clean);
            raw_primary_all.push(raw_primary[ei]);
            err_primary_all.push(err_primary_raw[ei]);
            dx_all.push(r.dx_px);
            dy_all.push(r.dy_px);
            if p_clean {
                dx_clean.push(r.dx_px);
                dy_clean.push(r.dy_px);
                if ab_mag < 90.0 {
                    mags_clean.push(ab_mag);
                }
            }

            light_curve.push(LookupEpochPoint {
                epoch_idx: ei,
                obs_id: ep.obs_id.clone(),
                start_time: ep.start_time.clone(),
                hours: (ep.hours_since_start * 10000.0).round() / 10000.0,
                align_rms_px: (ep.align_rms_px * 1000.0).round() / 1000.0,
                rel_flux_r15: (rel15 * 10000.0).round() / 10000.0,
                rel_flux_r25: (rel25 * 10000.0).round() / 10000.0,
                rel_flux_r35: (rel35 * 10000.0).round() / 10000.0,
                rel_err_r25: (rel_e25 * 10000.0).round() / 10000.0,
                raw_flux_r25: (raw_r25[ei] * 1000.0).round() / 1000.0,
                ab_mag_r25: ab_mag,
                dx_px: (r.dx_px * 1000.0).round() / 1000.0,
                dy_px: (r.dy_px * 1000.0).round() / 1000.0,
                sky_bg: (r.sky_bg * 1000.0).round() / 1000.0,
                dq_clean_r15: c15,
                dq_clean_r25: c25,
                dq_clean_r35: c35,
                rel_flux_primary: (p_rel * 10000.0).round() / 10000.0,
                rel_err_primary: (p_err * 10000.0).round() / 10000.0,
                ab_mag_primary: ab_mag_pri,
                dq_clean_primary: p_clean,
            });
        }
    }

    // Compute variability & centroid stats (reusing ProofPacket if already computed).
    let (
        median_ab_mag,
        amplitude_mag,
        von_neumann_eta,
        var_chi2_red,
        centroid_rms_px,
        event_centroid_shift_px,
        classification,
        vetting_status,
        planet_analysis,
        comparison_stars,
        stamp_size,
        stamp_ref,
        stamp_min,
        stamp_max,
        stamp_diff,
    ) = if let Some(pp) = existing_packet {
        (
            pp.median_ab_mag,
            pp.amplitude_mag,
            pp.von_neumann_eta,
            pp.var_chi2_red,
            pp.centroid_rms_px,
            pp.event_centroid_shift_px,
            pp.classification,
            pp.vetting_status,
            pp.planet_analysis,
            pp.comparison_stars,
            pp.stamp_size,
            pp.stamp_ref,
            pp.stamp_min,
            pp.stamp_max,
            pp.stamp_diff,
        )
    } else {
        let pa = analyze_light_curve(
            &hours_vec,
            &rel_primary,
            &err_primary,
            &clean_primary,
            1.0,
            0.5,
        );
        // Use the EXACT same `compute_star_curve_stats` helper as `reanalyze_archive`
        // so magnitude, amplitude, χ², η, centroid RMS, event shift, and vetting status agree 100%!
        let primary_anchor_opt = {
            let a = star.ref_flux(cfg.aperture) * zp_ap_master;
            if a.is_finite() && a > 0.0 {
                Some(a)
            } else {
                None
            }
        };
        let (med_mag, amp_mag, eta, chi2, c_rms, ev_shift, class, vetting) = if let Some(st) =
            compute_star_curve_stats_with_hours(
                &raw_primary_all,
                &err_primary_all,
                &dx_all,
                &dy_all,
                &clean_primary,
                Some(&hours_vec),
                primary_anchor_opt,
                eff_sys_floor_primary,
                sr_per_px,
            ) {
            let cls =
                classify_proof_signal(&pa, st.max_dip_sig, st.max_spike_sig, st.eta, st.chi2_red)
                    .to_string();
            (
                st.med_mag,
                st.amp_mag,
                st.eta,
                st.chi2_red,
                st.centroid_rms_px,
                st.event_centroid_shift_px,
                cls,
                st.vetting_status.to_string(),
            )
        } else {
            let (m_mag, a_mag) = if mags_clean.is_empty() {
                (to_ab_mag(med_r25), 0.0)
            } else {
                mags_clean.sort_by(|a, b| a.total_cmp(b));
                let med = mags_clean[mags_clean.len() / 2];
                let amp = mags_clean.last().copied().unwrap_or(med)
                    - mags_clean.first().copied().unwrap_or(med);
                (
                    (med * 100.0).round() / 100.0,
                    (amp * 1000.0).round() / 1000.0,
                )
            };
            let (e_fb, c_fb) =
                compute_variability_stats(&rel_primary, &err_primary, &clean_primary);
            let cr_fb = compute_centroid_rms(&dx_clean, &dy_clean);
            let es_fb = compute_event_centroid_shift(&light_curve);
            let cls_fb = classify_proof_signal(&pa, 0.0, 0.0, e_fb, c_fb).to_string();
            let vet_fb = if es_fb <= 0.25 && cr_fb <= 0.25 {
                "PASS"
            } else if es_fb <= 0.50 {
                "CHECK_CENTROID"
            } else {
                "BLEND_WARNING"
            }
            .to_string();
            (m_mag, a_mag, e_fb, c_fb, cr_fb, es_fb, cls_fb, vet_fb)
        };
        let nearby_pool: Vec<ArchiveStar> =
            if let (Some(ra), Some(dec)) = (star.ra_deg, star.dec_deg) {
                arc.cone_search_catalog(ra, dec, 45.0)
                    .map(|hits| hits.into_iter().map(|(s, _)| s).collect())
                    .unwrap_or_default()
            } else {
                arc.load_catalog().unwrap_or_default()
            };
        let comps = if let Some(ref mut rdr) = rcts_reader_opt {
            extract_nearby_comparison_stars_rcts(&nearby_pool, &star, rdr, sr_per_px)
        } else {
            extract_nearby_comparison_stars(&nearby_pool, &star, &epoch_records, &zp_r25, sr_per_px)
        };
        let (s_sz, s_ref, s_min, s_max, s_diff) = extract_stamps_for_star(
            &arc,
            &accepted_epochs,
            star_idx,
            &rel_primary,
            &clean_primary,
        );
        (
            med_mag, amp_mag, eta, chi2, c_rms, ev_shift, class, vetting, pa, comps, s_sz, s_ref,
            s_min, s_max, s_diff,
        )
    };

    // Assemble catalog IDs (prefer local registry, then online-resolved, then optional live enrichment).
    let (mut gaia_dr3, mut two_mass, mut vsx) = if let Some(ref re) = reg_entry {
        (re.gaia_dr3.clone(), re.two_mass.clone(), re.vsx.clone())
    } else {
        (matched.resolved_gaia, None, matched.resolved_vsx)
    };
    if cfg.enrich_online && (gaia_dr3.is_none() || vsx.is_none()) && ra_deg != 0.0 {
        let (g, tm, v) = query_catalogs_for_coord(ra_deg, dec_deg, cfg.radius_arcsec);
        if gaia_dr3.is_none() {
            gaia_dr3 = g;
        }
        if two_mass.is_none() {
            two_mass = tm;
        }
        if vsx.is_none() {
            vsx = v;
        }
    }

    let coords_3d = compute_sky_coords_3d(ra_deg, dec_deg, gaia_dr3.as_ref());
    let host_classification = classify_host_star(gaia_dr3.as_ref());
    let novelty_status = classify_novelty(&vetting_status, gaia_dr3.as_ref(), vsx.as_ref());
    let time_span_hours = match (accepted_epochs.first(), accepted_epochs.last()) {
        (Some(a), Some(b)) => {
            ((b.hours_since_start - a.hours_since_start) * 10000.0).round() / 10000.0
        }
        _ => 0.0,
    };
    let mut sky_cutouts = Vec::new();
    let raw_cache = arc.root().join("raw");
    if let Some(ref rgb_srcs) = cfg.roman_rgb_sources {
        match crate::cutout::build_native_roman_rgb_cutouts_with_policy(
            &rgb_srcs[0],
            &rgb_srcs[1],
            &rgb_srcs[2],
            &raw_cache,
            ra_deg,
            dec_deg,
            cfg.allow_online_resolve,
        ) {
            Ok(mut rom_rgb) => sky_cutouts.append(&mut rom_rgb),
            Err(e) => eprintln!("Warning: native Roman 3-filter RGB cutout failed: {e}"),
        }
    } else if let Some(rci_path) =
        find_rci1_for_archive(&arc, &manifest.master_obs_id, cfg.image_db_dir.as_deref())
    {
        // Fast <2 ms tiled RCI1 lookup: Original High-Res Roman | Extracted Model | Residual side by side!
        let nearby: Vec<ArchiveStar> = arc
            .cone_search_catalog(ra_deg, dec_deg, 15.0)
            .map(|hits| hits.into_iter().map(|(s, _)| s).collect())
            .unwrap_or_default();
        match crate::imgdb::build_rci1_side_by_side_cutouts(
            &rci_path, ra_deg, dec_deg, &nearby, 181,
        ) {
            Ok(mut panels) => sky_cutouts.append(&mut panels),
            Err(e) => eprintln!("Warning: RCI1 tiled cutout failed: {e}"),
        }
    } else if cfg.roman_native_cutout {
        if let Some(ref_ep) = accepted_epochs.first() {
            match crate::cutout::build_native_roman_mono_cutouts_with_policy(
                &ref_ep.source_uri,
                &raw_cache,
                ra_deg,
                dec_deg,
                cfg.allow_online_resolve,
            ) {
                Ok(mut rom_mono) => sky_cutouts.append(&mut rom_mono),
                Err(e) => eprintln!("Warning: native Roman L2 cutout failed: {e}"),
            }
        }
    }
    let ground_cutouts = build_sky_cutouts(
        ra_deg,
        dec_deg,
        cfg.fetch_rgb_cutouts && cfg.allow_online_resolve && sky_cutouts.len() < 3,
    );
    if sky_cutouts.is_empty() {
        sky_cutouts = ground_cutouts;
    } else if sky_cutouts.len() < 3 {
        if let Some(first_ground) = ground_cutouts.into_iter().next() {
            // Keep 1 ground-based survey panel alongside Roman Wide + Roman Zoom for a 3-panel comparison!
            sky_cutouts.push(first_ground);
        }
    }
    let epoch_stamps = extract_epoch_stamps_isolated(&arc, &accepted_epochs, star_idx, star.id);
    let stamp_size = if stamp_size > 0 {
        stamp_size
    } else if let Some(first_nonempty) = epoch_stamps.iter().find(|f| !f.is_empty()) {
        (first_nonempty.len() as f64).sqrt().round() as usize
    } else {
        0
    };
    let lookup_elapsed_ms = (t0.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;

    Ok(ObjectDossier {
        query: q_trim.to_string(),
        aperture_used: cfg.aperture.as_str().to_string(),
        matched_by: matched.matched_by,
        match_sep_arcsec: (matched.match_sep_arcsec * 1000.0).round() / 1000.0,
        lookup_elapsed_ms,
        archive_dir: matched.archive_path.display().to_string(),
        catalog_digest: manifest.catalog_digest,
        snapshot_digest: manifest.snapshot_digest,
        filter: manifest.filter,
        detector: manifest.detector,
        star_id: star.id,
        candidate_id,
        j2000_coord,
        x_ref: (star.x_ref * 1000.0).round() / 1000.0,
        y_ref: (star.y_ref * 1000.0).round() / 1000.0,
        ra_deg,
        dec_deg,
        coords_3d,
        fwhm_px: star.fwhm_px,
        sharpness: star.sharpness,
        roundness: star.roundness,
        is_extended: star.is_extended,
        median_ab_mag,
        amplitude_mag,
        von_neumann_eta,
        var_chi2_red,
        centroid_rms_px,
        event_centroid_shift_px,
        classification,
        vetting_status,
        novelty_status,
        host_classification,
        gaia_dr3,
        two_mass,
        vsx,
        epochs_count: accepted_epochs.len(),
        time_span_hours,
        planet_analysis,
        light_curve,
        comparison_stars,
        stamp_size,
        stamp_ref,
        stamp_min,
        stamp_max,
        stamp_diff,
        epoch_stamps,
        sky_cutouts,
    })
}

/// Builds multi-survey CDS HiPS2FITS cutout descriptors (`45"` FOV, `200x200 px`) for `(ra_deg, dec_deg)`
/// and optionally fetches the tiny JPEG images in parallel as inline base64 data URIs.
pub fn build_sky_cutouts(ra_deg: f64, dec_deg: f64, fetch_live: bool) -> Vec<SkyCutout> {
    if !ra_deg.is_finite() || !dec_deg.is_finite() || (ra_deg == 0.0 && dec_deg == 0.0) {
        return Vec::new();
    }
    let fov_arcsec = 45.0;
    let fov_deg = fov_arcsec / 3600.0;
    let specs: Vec<(&str, &str, &str)> = if dec_deg > -30.0 {
        vec![
            (
                "Pan-STARRS DR1",
                "Optical RGB (g/r/z)",
                "CDS/P/PanSTARRS/DR1/color-z-zg-g",
            ),
            ("2MASS Near-IR", "IR RGB (J/H/Ks)", "CDS/P/2MASS/color"),
            ("DSS2 Optical", "Optical RGB", "CDS/P/DSS2/color"),
        ]
    } else {
        vec![
            ("DSS2 Optical", "Optical RGB", "CDS/P/DSS2/color"),
            ("2MASS Near-IR", "IR RGB (J/H/Ks)", "CDS/P/2MASS/color"),
            (
                "AllWISE Mid-IR",
                "Mid-IR RGB (W1/W2/W4)",
                "CDS/P/allWISE/color",
            ),
        ]
    };

    let mut cutouts: Vec<SkyCutout> = specs
        .into_iter()
        .map(|(survey, band_info, hips)| {
            let url = format!(
                "https://alasky.cds.unistra.fr/hips-image-services/hips2fits?hips={hips}&ra={ra_deg:.6}&dec={dec_deg:.6}&fov={fov_deg:.5}&width=200&height=200&format=jpg"
            );
            SkyCutout {
                survey: survey.to_string(),
                band_info: band_info.to_string(),
                fov_arcsec,
                url,
                data_uri: None,
            }
        })
        .collect();

    if fetch_live {
        std::thread::scope(|scope| {
            let handles: Vec<_> = cutouts
                .iter()
                .map(|c| {
                    let u = c.url.clone();
                    scope.spawn(move || fetch_jpeg_data_uri(&u))
                })
                .collect();
            for (c, h) in cutouts.iter_mut().zip(handles) {
                if let Ok(Some(uri)) = h.join() {
                    c.data_uri = Some(uri);
                }
            }
        });
    }
    cutouts
}

fn fetch_jpeg_data_uri(url: &str) -> Option<String> {
    let out = std::process::Command::new("curl")
        .args(["-fsSL", "--max-time", "10", url])
        .output()
        .ok()?;
    if !out.status.success() || out.stdout.len() < 128 {
        return None;
    }
    // Verify JPEG magic (0xFF 0xD8) so error pages are never embedded.
    if out.stdout[0] != 0xFF || out.stdout[1] != 0xD8 {
        return None;
    }
    Some(format!(
        "data:image/jpeg;base64,{}",
        encode_base64(&out.stdout)
    ))
}

pub(crate) fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn resolve_in_archives(
    archives: &[PathBuf],
    query: &str,
    cfg: &LookupConfig,
) -> io::Result<MatchedTarget> {
    let q_norm = normalize_id_token(query);

    // 1. Direct match inside any local `analysis/candidate_registry.json`
    //    (strictly guarded by `catalog_digest` matching the archive's manifest!).
    for arc_dir in archives {
        let Ok(arc) = RomanArchive::open_existing(arc_dir) else {
            continue;
        };
        let Ok(manifest) = arc.load_manifest() else {
            continue;
        };
        let reg_path = arc_dir.join("analysis").join("candidate_registry.json");
        let Ok(bytes) = fs::read(&reg_path) else {
            continue;
        };
        let Ok(reg) = serde_json::from_slice::<CandidateRegistry>(&bytes) else {
            continue;
        };
        if !manifest.catalog_digest.is_empty()
            && (reg.catalog_digest.is_empty() || reg.catalog_digest != manifest.catalog_digest)
        {
            continue;
        }
        for entry in reg.entries {
            let cid = if entry.candidate_id.is_empty() {
                format_candidate_id(entry.ra_deg, entry.dec_deg)
            } else {
                entry.candidate_id.clone()
            };
            if normalize_id_token(&cid) == q_norm {
                return Ok(MatchedTarget {
                    archive_path: arc_dir.clone(),
                    star_id: entry.star_id,
                    matched_by: "local_registry_candidate_id".to_string(),
                    match_sep_arcsec: 0.0,
                    reg_entry: Some(entry),
                    resolved_gaia: None,
                    resolved_vsx: None,
                });
            }
            if let Some(ref g) = entry.gaia_dr3 {
                if normalize_id_token(&g.source_id) == q_norm {
                    let sep = g.sep_arcsec;
                    return Ok(MatchedTarget {
                        archive_path: arc_dir.clone(),
                        star_id: entry.star_id,
                        matched_by: "local_registry_gaia_dr3".to_string(),
                        match_sep_arcsec: sep,
                        reg_entry: Some(entry),
                        resolved_gaia: None,
                        resolved_vsx: None,
                    });
                }
            }
            if let Some(ref v) = entry.vsx {
                if normalize_id_token(&v.name) == q_norm {
                    let sep = v.sep_arcsec;
                    return Ok(MatchedTarget {
                        archive_path: arc_dir.clone(),
                        star_id: entry.star_id,
                        matched_by: "local_registry_vsx".to_string(),
                        match_sep_arcsec: sep,
                        reg_entry: Some(entry),
                        resolved_gaia: None,
                        resolved_vsx: None,
                    });
                }
            }
            if let Some(ref tm) = entry.two_mass {
                if normalize_id_token(&tm.designation) == q_norm {
                    let sep = tm.sep_arcsec;
                    return Ok(MatchedTarget {
                        archive_path: arc_dir.clone(),
                        star_id: entry.star_id,
                        matched_by: "local_registry_2mass".to_string(),
                        match_sep_arcsec: sep,
                        reg_entry: Some(entry),
                        resolved_gaia: None,
                        resolved_vsx: None,
                    });
                }
            }
            if normalize_id_token(&entry.j2000_coord) == q_norm {
                return Ok(MatchedTarget {
                    archive_path: arc_dir.clone(),
                    star_id: entry.star_id,
                    matched_by: "local_registry_j2000".to_string(),
                    match_sep_arcsec: 0.0,
                    reg_entry: Some(entry),
                    resolved_gaia: None,
                    resolved_vsx: None,
                });
            }
        }
    }

    // 2. Direct local star ID (`#4070`, `star:4070`, or short integer `< 10` digits).
    let maybe_star_id = query
        .strip_prefix('#')
        .or_else(|| query.strip_prefix("star:"))
        .or_else(|| query.strip_prefix("STAR:"))
        .or_else(|| {
            if query.len() <= 7 && query.bytes().all(|b| b.is_ascii_digit()) {
                Some(query)
            } else {
                None
            }
        })
        .and_then(|s| s.parse::<usize>().ok());

    if let Some(sid) = maybe_star_id {
        // Prefer an archive where this star is in `proof_packets.json`, otherwise the first archive containing it.
        // Transparently resolves cached/online thin shards (`blob_ref.json`) before catalog lookup!
        let mut fallback: Option<PathBuf> = None;
        for arc_dir in archives {
            let Ok(eff_dir) = crate::blob::hydrate_shard_to_cache(
                arc_dir,
                std::path::Path::new("out/blob_cache"),
                cfg.allow_online_resolve,
            ) else {
                continue;
            };
            let Ok(arc) = RomanArchive::open_existing(&eff_dir) else {
                continue;
            };
            if arc.find_star_by_id(sid).ok().flatten().is_none() {
                continue;
            }
            if fallback.is_none() {
                fallback = Some(arc_dir.clone());
            }
            let pp_path = arc.analysis_dir().join("proof_packets.json");
            if let Ok(bytes) = fs::read(&pp_path) {
                if let Ok(packets) = serde_json::from_slice::<Vec<ProofPacket>>(&bytes) {
                    if packets.iter().any(|p| p.star_id == sid) {
                        return Ok(MatchedTarget {
                            archive_path: arc_dir.clone(),
                            star_id: sid,
                            matched_by: "local_star_id".to_string(),
                            match_sep_arcsec: 0.0,
                            reg_entry: None,
                            resolved_gaia: None,
                            resolved_vsx: None,
                        });
                    }
                }
            }
        }
        if let Some(arc_dir) = fallback {
            return Ok(MatchedTarget {
                archive_path: arc_dir,
                star_id: sid,
                matched_by: "local_star_id".to_string(),
                match_sep_arcsec: 0.0,
                reg_entry: None,
                resolved_gaia: None,
                resolved_vsx: None,
            });
        }
    }

    // 3. Direct coordinate query (`RA Dec`, sexagesimal, `RSA J...`, `2MASS J...`).
    if let Some((ra, dec)) = parse_coordinate_query(query) {
        if let Some(hit) = cone_search_archives(
            archives,
            ra,
            dec,
            cfg.radius_arcsec,
            "coordinate_cone",
            cfg.allow_online_resolve,
        )? {
            return Ok(hit);
        }
    }

    // 4. Online external official ID resolution (Gaia DR3 ID or VSX/OGLE name -> RA/Dec -> local cone search).
    if cfg.allow_online_resolve {
        if let Ok(Some(resolved)) = resolve_external_id(query) {
            if let Some(mut hit) = cone_search_archives(
                archives,
                resolved.ra_deg,
                resolved.dec_deg,
                cfg.radius_arcsec,
                "online_id_resolved_cone",
                cfg.allow_online_resolve,
            )? {
                hit.resolved_gaia = resolved.gaia_dr3.map(|mut g| {
                    g.sep_arcsec = hit.match_sep_arcsec;
                    g
                });
                hit.resolved_vsx = resolved.vsx.map(|mut v| {
                    v.sep_arcsec = hit.match_sep_arcsec;
                    v
                });
                return Ok(hit);
            }
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "Resolved '{query}' to ({:.6}, {:.6}), but no star within {:.2}\" exists in the searched local archives",
                    resolved.ra_deg, resolved.dec_deg, cfg.radius_arcsec
                ),
            ));
        }
    }

    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!(
            "Could not match '{query}' in any local archive (searched {} archive(s))",
            archives.len()
        ),
    ))
}

fn cone_search_archives(
    archives: &[PathBuf],
    ra_deg: f64,
    dec_deg: f64,
    radius_arcsec: f64,
    matched_by: &str,
    allow_online: bool,
) -> io::Result<Option<MatchedTarget>> {
    let mut best: Option<MatchedTarget> = None;
    for arc_dir in archives {
        let Ok(eff_dir) = crate::blob::hydrate_shard_to_cache(
            arc_dir,
            std::path::Path::new("out/blob_cache"),
            allow_online,
        ) else {
            continue;
        };
        let Ok(arc) = RomanArchive::open_existing(&eff_dir) else {
            continue;
        };
        let Ok(hits) = arc.cone_search_catalog(ra_deg, dec_deg, radius_arcsec) else {
            continue;
        };
        if let Some((s, sep)) = hits.into_iter().next() {
            if best.as_ref().is_none_or(|b| sep < b.match_sep_arcsec) {
                best = Some(MatchedTarget {
                    archive_path: arc_dir.clone(),
                    star_id: s.id,
                    matched_by: matched_by.to_string(),
                    match_sep_arcsec: sep,
                    reg_entry: None,
                    resolved_gaia: None,
                    resolved_vsx: None,
                });
            }
        }
    }
    Ok(best)
}

fn median_positive(vals: &[f32], fallback: f32) -> f32 {
    let mut pos: Vec<f32> = vals
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v > 0.0)
        .collect();
    if pos.is_empty() {
        return fallback;
    }
    pos.sort_by(|a, b| a.total_cmp(b));
    pos[pos.len() / 2]
}

fn compute_variability_stats(rel: &[f32], err: &[f32], clean: &[bool]) -> (f32, f32) {
    let pts: Vec<(f32, f32)> = rel
        .iter()
        .zip(err.iter())
        .zip(clean.iter())
        .filter_map(|((&r, &e), &c)| (c && r.is_finite() && e > 0.0).then_some((r, e)))
        .collect();
    if pts.len() < 3 {
        return (2.0, 0.0);
    }
    let n = pts.len() as f64;
    let mean = pts.iter().map(|(r, _)| *r as f64).sum::<f64>() / n;
    let var = pts
        .iter()
        .map(|(r, _)| (*r as f64 - mean).powi(2))
        .sum::<f64>()
        / (n - 1.0);
    let diff2 = pts
        .windows(2)
        .map(|w| (w[1].0 as f64 - w[0].0 as f64).powi(2))
        .sum::<f64>()
        / (n - 1.0);
    let eta = if var > 1e-12 { diff2 / var } else { 2.0 };
    let chi2 = pts
        .iter()
        .map(|(r, e)| ((*r as f64 - mean) / (*e as f64)).powi(2))
        .sum::<f64>()
        / (n - 1.0);
    (
        (eta * 1000.0).round() as f32 / 1000.0,
        (chi2 * 100.0).round() as f32 / 100.0,
    )
}

fn compute_centroid_rms(dx: &[f32], dy: &[f32]) -> f32 {
    if dx.is_empty() {
        return 0.0;
    }
    let mx = dx.iter().copied().sum::<f32>() / dx.len() as f32;
    let my = dy.iter().copied().sum::<f32>() / dy.len() as f32;
    let rms = (dx
        .iter()
        .zip(dy.iter())
        .map(|(&x, &y)| (x - mx).powi(2) + (y - my).powi(2))
        .sum::<f32>()
        / dx.len() as f32)
        .sqrt();
    (rms * 1000.0).round() / 1000.0
}

fn compute_event_centroid_shift(lc: &[LookupEpochPoint]) -> f32 {
    let clean: Vec<&LookupEpochPoint> = lc.iter().filter(|p| p.dq_clean_r25).collect();
    if clean.len() < 4 {
        return 0.0;
    }
    let bx = clean.iter().map(|p| p.dx_px).sum::<f32>() / clean.len() as f32;
    let by = clean.iter().map(|p| p.dy_px).sum::<f32>() / clean.len() as f32;
    let mut ranked = clean.clone();
    ranked.sort_by(|a, b| {
        (b.rel_flux_r25 - 1.0)
            .abs()
            .total_cmp(&(a.rel_flux_r25 - 1.0).abs())
    });
    let k = (clean.len() / 5).clamp(1, 3);
    let ex = ranked[..k].iter().map(|p| p.dx_px).sum::<f32>() / k as f32;
    let ey = ranked[..k].iter().map(|p| p.dy_px).sum::<f32>() / k as f32;
    let shift = (ex - bx).hypot(ey - by);
    (shift * 1000.0).round() / 1000.0
}

fn find_rci1_for_archive(
    arc: &RomanArchive,
    master_obs_id: &str,
    explicit_dir: Option<&std::path::Path>,
) -> Option<PathBuf> {
    let fname = format!("{master_obs_id}.rci1");
    let mut candidates = Vec::new();
    if let Some(d) = explicit_dir {
        candidates.push(d.join(&fname));
    }
    candidates.push(arc.root().join("images").join(&fname));
    if let Some(parent) = arc.root().parent() {
        candidates.push(parent.join("roman_images").join(&fname));
    }
    candidates.into_iter().find(|p| p.exists())
}

fn extract_nearby_comparison_stars_rcts(
    catalog: &[ArchiveStar],
    target: &ArchiveStar,
    rdr: &mut crate::tsdb::RctsReader,
    sr_per_px: f64,
) -> Vec<ComparisonStarCurve> {
    let mut neighbors: Vec<(usize, f64)> = catalog
        .iter()
        .enumerate()
        .filter(|(_, s)| s.id != target.id && !s.is_extended && s.ref_flux_r25 > 0.0)
        .map(|(pos, s)| {
            let d = (s.x_ref - target.x_ref).hypot(s.y_ref - target.y_ref);
            (pos, d)
        })
        .filter(|&(_, d)| (15.0..=400.0).contains(&d))
        .collect();
    neighbors.sort_by(|a, b| a.1.total_cmp(&b.1));

    let mut out = Vec::new();
    for (pos, dist_px) in neighbors.into_iter().take(24) {
        let s = &catalog[pos];
        let Ok(ts) = rdr.load_star(s.id) else {
            continue;
        };
        let rels: Vec<f32> = ts
            .points
            .iter()
            .map(|p| (p.rel_r25 * 10000.0).round() / 10000.0)
            .collect();
        let rms = (rels.iter().map(|&r| (r - 1.0).powi(2)).sum::<f32>() / rels.len().max(1) as f32)
            .sqrt();
        if rms < 0.04 {
            let jy = (ts.base_flux_r25 as f64) * 1e6 * sr_per_px;
            let mag = if jy > 1e-12 {
                ((-2.5 * (jy / 3631.0).log10()) * 100.0).round() as f32 / 100.0
            } else {
                99.0
            };
            out.push(ComparisonStarCurve {
                star_id: s.id,
                x: (s.x_ref * 100.0).round() / 100.0,
                y: (s.y_ref * 100.0).round() / 100.0,
                distance_px: (dist_px * 10.0).round() / 10.0,
                median_ab_mag: mag,
                rel_fluxes: rels,
            });
            if out.len() >= 4 {
                break;
            }
        }
    }
    out
}

fn extract_nearby_comparison_stars(
    catalog: &[ArchiveStar],
    target: &ArchiveStar,
    epoch_records: &[Vec<RawStarEpoch>],
    zp_r25: &[f64],
    sr_per_px: f64,
) -> Vec<ComparisonStarCurve> {
    let mut neighbors: Vec<(usize, f64)> = catalog
        .iter()
        .enumerate()
        .filter(|(_, s)| s.id != target.id && !s.is_extended && s.ref_flux_r25 > 0.0)
        .map(|(pos, s)| {
            let d = (s.x_ref - target.x_ref).hypot(s.y_ref - target.y_ref);
            (pos, d)
        })
        .filter(|&(_, d)| (15.0..=400.0).contains(&d))
        .collect();
    neighbors.sort_by(|a, b| a.1.total_cmp(&b.1));

    let mut out = Vec::new();
    for (pos, dist_px) in neighbors.into_iter().take(40) {
        let s = &catalog[pos];
        let star_idx = s.id;
        let fluxes: Vec<f32> = epoch_records
            .iter()
            .enumerate()
            .map(|(ei, recs)| {
                recs.get(star_idx)
                    .map(|r| r.flux_r25 * zp_r25[ei] as f32)
                    .unwrap_or(0.0)
            })
            .collect();
        let med = median_positive(&fluxes, s.ref_flux_r25.max(1e-6));
        let rels: Vec<f32> = fluxes
            .iter()
            .map(|&f| ((f / med) * 10000.0).round() / 10000.0)
            .collect();
        let rms = (rels.iter().map(|&r| (r - 1.0).powi(2)).sum::<f32>() / rels.len().max(1) as f32)
            .sqrt();
        if rms < 0.04 {
            let jy = (med as f64) * 1e6 * sr_per_px;
            let mag = if jy > 1e-12 {
                ((-2.5 * (jy / 3631.0).log10()) * 100.0).round() as f32 / 100.0
            } else {
                99.0
            };
            out.push(ComparisonStarCurve {
                star_id: s.id,
                x: (s.x_ref * 100.0).round() / 100.0,
                y: (s.y_ref * 100.0).round() / 100.0,
                distance_px: (dist_px * 10.0).round() / 10.0,
                median_ab_mag: mag,
                rel_fluxes: rels,
            });
            if out.len() >= 4 {
                break;
            }
        }
    }
    out
}

fn extract_stamps_for_star(
    arc: &RomanArchive,
    accepted_epochs: &[&crate::archive::ArchiveEpochEntry],
    star_idx: usize,
    rel: &[f32],
    clean: &[bool],
) -> (usize, Vec<f32>, Vec<f32>, Vec<f32>, Vec<f32>) {
    let Some(first_with_stamps) = accepted_epochs.iter().position(|e| e.stamp_file.is_some())
    else {
        return (0, Vec::new(), Vec::new(), Vec::new(), Vec::new());
    };
    let mut min_ei = first_with_stamps;
    let mut max_ei = first_with_stamps;
    for (ei, ep) in accepted_epochs.iter().enumerate() {
        if ep.stamp_file.is_none() || !clean.get(ei).copied().unwrap_or(false) {
            continue;
        }
        if rel[ei] < rel[min_ei] {
            min_ei = ei;
        }
        if rel[ei] > rel[max_ei] {
            max_ei = ei;
        }
    }
    let load_one = |ei: usize| -> Option<(usize, Vec<f32>)> {
        let sf = accepted_epochs[ei].stamp_file.as_deref()?;
        let (sz, cube) = arc.load_epoch_stamps(sf).ok()?;
        let st = cube.get(star_idx)?.clone();
        Some((sz, st))
    };
    let (Some((sz, s_ref)), Some((_, s_min)), Some((_, s_max))) = (
        load_one(first_with_stamps),
        load_one(min_ei),
        load_one(max_ei),
    ) else {
        return (0, Vec::new(), Vec::new(), Vec::new(), Vec::new());
    };
    let s_diff: Vec<f32> = s_max
        .iter()
        .zip(s_min.iter())
        .map(|(&a, &b)| ((a - b) * 1000.0).round() / 1000.0)
        .collect();
    (sz, s_ref, s_min, s_max, s_diff)
}

/// Loads every epoch's `15x15` pixel cutout for `star_idx` when `RCS1` stamp cubes are archived,
/// OR falls back to compact isolated `analysis/candidate_stamps.json` for `star_id`.
/// Applies a smooth radial neighbor-stripping mask (`r <= 3.6 px` full, taper to `0` at `5.0 px`)
/// so only the target star's own pixels appear in the looping timeline without neighbor duplication.
fn extract_epoch_stamps_isolated(
    arc: &RomanArchive,
    accepted_epochs: &[&crate::archive::ArchiveEpochEntry],
    star_idx: usize,
    star_id: usize,
) -> Vec<Vec<f32>> {
    if accepted_epochs.iter().any(|e| e.stamp_file.is_some()) {
        let mut frames = Vec::with_capacity(accepted_epochs.len());
        for ep in accepted_epochs {
            let Some(sf) = ep.stamp_file.as_deref() else {
                frames.push(Vec::new());
                continue;
            };
            let Ok((sz, cube)) = arc.load_epoch_stamps(sf) else {
                frames.push(Vec::new());
                continue;
            };
            let Some(raw) = cube.get(star_idx) else {
                frames.push(Vec::new());
                continue;
            };
            frames.push(crate::timeseries::isolate_stamp_radial(raw, sz));
        }
        return frames;
    }

    // Fallback: compact per-epoch isolated candidate stamps (`analysis/candidate_stamps.json`)!
    if let Some(store) = crate::timeseries::load_candidate_stamp_store(arc) {
        if let Some(by_obs) = store.stars.get(&star_id) {
            let n_st = store.stamp_size * store.stamp_size;
            let frames: Vec<Vec<f32>> = accepted_epochs
                .iter()
                .map(|ep| {
                    by_obs
                        .get(&ep.obs_id)
                        .filter(|st| st.len() == n_st)
                        .cloned()
                        .unwrap_or_default()
                })
                .collect();
            if frames.iter().any(|f| !f.is_empty()) {
                return frames;
            }
        }
    }
    Vec::new()
}

/// Renders a standalone, zero-dependency interactive HTML dossier for a looked-up star
/// (multi-aperture light curve, centroid vetting, 3D Milky Way position map, and catalog table).
pub fn render_dossier_html(d: &ObjectDossier) -> String {
    let data_json = serde_json::to_string(d).unwrap_or_else(|_| "{}".to_string());
    let safe_json = data_json.replace("</", "<\\/");

    let primary_title = d
        .vsx
        .as_ref()
        .map(|v| v.name.clone())
        .or_else(|| {
            d.gaia_dr3
                .as_ref()
                .map(|g| format!("Gaia DR3 {}", g.source_id))
        })
        .or_else(|| d.two_mass.as_ref().map(|t| t.designation.clone()))
        .unwrap_or_else(|| d.candidate_id.clone());

    let gaia_label = d
        .gaia_dr3
        .as_ref()
        .map(|g| {
            format!(
                "Gaia DR3 {} ({:.2}\", G={})",
                g.source_id,
                g.sep_arcsec,
                g.g_mag
                    .map(|m| format!("{m:.2}"))
                    .unwrap_or_else(|| "n/a".into())
            )
        })
        .unwrap_or_else(|| "None (optical dropout / IR-only)".to_string());

    let vsx_label = d
        .vsx
        .as_ref()
        .map(|v| {
            let per = v
                .period_days
                .map(|p| format!(", P={p:.4} d"))
                .unwrap_or_default();
            format!("{} ({}{})", v.name, v.var_type, per)
        })
        .unwrap_or_else(|| "Uncataloged in AAVSO VSX".to_string());

    let twomass_label = d
        .two_mass
        .as_ref()
        .map(|t| {
            format!(
                "{} ({:.2}\", J={}, H={}, K={})",
                t.designation,
                t.sep_arcsec,
                t.j_mag
                    .map(|v| format!("{v:.2}"))
                    .unwrap_or_else(|| "-".into()),
                t.h_mag
                    .map(|v| format!("{v:.2}"))
                    .unwrap_or_else(|| "-".into()),
                t.k_mag
                    .map(|v| format!("{v:.2}"))
                    .unwrap_or_else(|| "-".into()),
            )
        })
        .unwrap_or_else(|| "—".to_string());

    let dist_label = match d.coords_3d.distance_pc {
        Some(dist) => match d.coords_3d.distance_err_pc {
            Some(err) => format!("{dist:.0} ± {err:.0} pc ({})", d.coords_3d.distance_source),
            None => format!("{dist:.0} pc ({})", d.coords_3d.distance_source),
        },
        None => format!("Unavailable ({})", d.coords_3d.distance_source),
    };

    let xyz_label = match d.coords_3d.galactocentric_xyz_pc {
        Some([x, y, z]) => format!("X={x:.0} pc, Y={y:.0} pc, Z={z:.0} pc (Galactocentric)"),
        None => format!(
            "Unit sightline u_gal = [{:.4}, {:.4}, {:.4}] (l={:.3}°, b={:.3}°)",
            d.coords_3d.unit_vec_galactic[0],
            d.coords_3d.unit_vec_galactic[1],
            d.coords_3d.unit_vec_galactic[2],
            d.coords_3d.galactic_l_deg,
            d.coords_3d.galactic_b_deg,
        ),
    };

    let novelty_color = match d.novelty_status.as_str() {
        "KNOWN_VARIABLE" => "#38bdf8",
        "NOVEL_CANDIDATE" => "#4ade80",
        _ => "#fbbf24",
    };

    let filter_str = d.filter.as_deref().unwrap_or("F146");
    let det_str = d.detector.as_deref().unwrap_or("WFI");
    let cat_short: String = d.catalog_digest.chars().take(12).collect();
    let snap_short: String = d.snapshot_digest.chars().take(12).collect();
    let primary_ap_btn = match d.aperture_used.as_str() {
        "psf" => r#"<button class="active" data-ap="psf">PSF Fit (Primary)</button>"#,
        "dia" => r#"<button class="active" data-ap="dia">DIA Diff (Primary)</button>"#,
        _ => "",
    };
    let r25_cls = if d.aperture_used == "r25" {
        r#" class="active""#
    } else {
        ""
    };
    let r15_cls = if d.aperture_used == "r15" {
        r#" class="active""#
    } else {
        ""
    };
    let r35_cls = if d.aperture_used == "r35" {
        r#" class="active""#
    } else {
        ""
    };

    format!(
        r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>{primary_title} — Roman Star Dossier</title>
<style>
  :root {{
    --bg: #0b1020; --panel: #131b31; --border: #253357;
    --text: #e6eefc; --muted: #8ea2c8; --accent: #38bdf8;
    --green: #4ade80; --amber: #fbbf24; --rose: #fb7185; --violet: #a78bfa;
  }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0; padding: 0; background: transparent; color: var(--foreground, #e6eefc);
    font-family: var(--font-sans, -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Inter, sans-serif);
    line-height: 1.45;
  }}
  .wrap {{ max-width: 1180px; margin: 0 auto; display: grid; gap: 12px; }}
  .hero {{
    background: var(--card, #131b31);
    border: 1px solid var(--border, #253357); border-radius: var(--radius, 12px); padding: 14px 16px;
    display: flex; flex-wrap: wrap; justify-content: space-between; gap: 10px; align-items: center;
  }}
  .hero h1 {{ margin: 0 0 3px 0; font-size: 19px; letter-spacing: -0.01em; }}
  .sub {{ color: var(--muted-foreground, #8ea2c8); font-size: 12px; font-family: var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace); }}
  .badges {{ display: flex; flex-wrap: wrap; gap: 6px; }}
  .badge {{
    padding: 3px 9px; border-radius: 999px; font-size: 11.5px; font-weight: 600;
    border: 1px solid var(--border, #253357); background: var(--secondary, #0f172a);
  }}
  .kpis {{
    display: grid; grid-template-columns: repeat(auto-fit, minmax(125px, 1fr)); gap: 10px;
  }}
  .kpi {{
    background: var(--card, #131b31); border: 1px solid var(--border, #253357); border-radius: var(--radius, 10px); padding: 10px 12px;
  }}
  .kpi .lbl {{ color: var(--muted-foreground, #8ea2c8); font-size: 10.5px; text-transform: uppercase; letter-spacing: 0.05em; }}
  .kpi .val {{ font-size: 16px; font-weight: 700; margin-top: 2px; }}
  .kpi .hint {{ color: var(--muted-foreground, #8ea2c8); font-size: 11px; margin-top: 2px; }}
  .grid2 {{ display: grid; grid-template-columns: 1.45fr 1fr; gap: 12px; }}
  @media (max-width: 620px) {{ .grid2 {{ grid-template-columns: 1fr; }} }}
  .card {{
    background: var(--card, #131b31); border: 1px solid var(--border, #253357); border-radius: var(--radius, 12px); padding: 14px 16px;
  }}
  .card-hdr {{
    display: flex; justify-content: space-between; align-items: center; flex-wrap: wrap;
    gap: 8px; margin-bottom: 10px;
  }}
  .card h2 {{ margin: 0; font-size: 15px; font-weight: 600; }}
  .btns {{ display: flex; gap: 6px; flex-wrap: wrap; }}
  button {{
    background: #0f172a; color: var(--text); border: 1px solid var(--border);
    border-radius: 8px; padding: 4px 10px; font-size: 12px; cursor: pointer;
  }}
  button.active {{ background: #1d4ed8; border-color: #60a5fa; color: #fff; }}
  canvas {{ width: 100%; display: block; border-radius: 8px; background: #090e1c; }}
  table {{ width: 100%; border-collapse: collapse; font-size: 12.5px; }}
  th, td {{ text-align: left; padding: 6px 8px; border-bottom: 1px solid #1e2a48; }}
  th {{ color: var(--muted); font-weight: 500; width: 34%; }}
  td {{ font-family: ui-monospace, SFMono-Regular, Menlo, monospace; word-break: break-word; }}
  .stamps {{ display: grid; grid-template-columns: repeat(4, 1fr); gap: 10px; margin-top: 8px; }}
  .stamp-box {{ text-align: center; font-size: 11px; color: var(--muted); }}
  .stamp-box canvas {{ image-rendering: pixelated; aspect-ratio: 1 / 1; }}
  .loop-stage {{
    display: grid; grid-template-columns: 376px 1fr; gap: 14px; align-items: start;
  }}
  @media (max-width: 720px) {{ .loop-stage {{ grid-template-columns: 1fr; }} }}
  .loop-player {{
    display: flex; flex-direction: column; gap: 8px; align-items: center;
  }}
  .loop-dual {{
    display: grid; grid-template-columns: 1fr 1fr; gap: 10px; width: 100%;
  }}
  .loop-dual-box {{
    display: flex; flex-direction: column; align-items: center; gap: 4px;
    font-size: 10.5px; color: var(--muted); font-family: ui-monospace, monospace;
  }}
  .loop-player canvas {{
    width: 180px; height: 180px; image-rendering: pixelated;
    border: 1px solid var(--border, #253357); border-radius: 10px; background: #050811;
  }}
  .loop-cadence-bar {{
    width: 100%; height: 38px; display: block;
  }}
  .loop-telemetry {{
    width: 100%; display: flex; justify-content: space-between; font-size: 11px;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace; color: var(--muted);
  }}
  .filmstrip {{
    display: grid; grid-template-columns: repeat(auto-fill, minmax(46px, 1fr)); gap: 6px;
    max-height: 220px; overflow-y: auto; padding-right: 2px;
  }}
  .film-frame {{
    cursor: pointer; border: 1px solid #1e2a48; border-radius: 6px; padding: 3px;
    background: #090e1c; text-align: center; font-size: 9.5px;
    font-family: ui-monospace, monospace; color: var(--muted);
  }}
  .film-frame.active {{ border-color: #38bdf8; box-shadow: 0 0 0 1px #38bdf8; color: #e6eefc; }}
  .film-frame canvas {{ width: 100%; aspect-ratio: 1 / 1; image-rendering: pixelated; border-radius: 4px; }}
  .rgb-grid {{ display: grid; grid-template-columns: repeat(3, 1fr); gap: 10px; }}
  @media (max-width: 520px) {{ .rgb-grid {{ grid-template-columns: 1fr; }} }}
  .rgb-box {{
    position: relative; border-radius: 10px; overflow: hidden;
    border: 1px solid var(--border, #253357); background: #090e1c;
  }}
  .rgb-box img {{ width: 100%; aspect-ratio: 1 / 1; object-fit: cover; display: block; }}
  .rgb-reticle {{
    position: absolute; inset: 0; pointer-events: none;
  }}
  .rgb-cap {{
    padding: 6px 8px; font-size: 11px; display: flex; justify-content: space-between;
    color: var(--muted-foreground, #8ea2c8); background: rgba(9,14,28,0.85);
    font-family: var(--font-mono, ui-monospace, monospace);
  }}
  .rgb-cap strong {{ color: var(--foreground, #e6eefc); font-weight: 600; }}
  .footer {{ color: var(--muted); font-size: 11.5px; text-align: right; font-family: ui-monospace, monospace; }}
</style>
</head>
<body>
<div class="wrap">
  <div class="hero">
    <div>
      <h1>{primary_title}</h1>
      <div class="sub">{cid} &nbsp;|&nbsp; Star #{sid} &nbsp;|&nbsp; J2000 {j2000} &nbsp;|&nbsp; Roman {filter_str} / {det_str}</div>
    </div>
    <div class="badges">
      <span class="badge" style="color:{novelty_color};border-color:{novelty_color}">{novelty}</span>
      <span class="badge" style="color:#a78bfa">{class_name}</span>
      <span class="badge" style="color:#38bdf8">Vetting: {vetting}</span>
      <span class="badge" style="color:#94a3b8">{host}</span>
    </div>
  </div>

  <div class="kpis">
    <div class="kpi"><div class="lbl">Roman AB Mag</div><div class="val">{ab_mag:.2}</div><div class="hint">Amplitude: {amp:.3} mag</div></div>
    <div class="kpi"><div class="lbl">Epochs / Span</div><div class="val">{n_ep} epochs</div><div class="hint">{span:.2} hours baseline</div></div>
    <div class="kpi"><div class="lbl">Variability (&chi;&sup2; / &eta;)</div><div class="val">{chi2:.1} / {eta:.2}</div><div class="hint">Low &eta; = coherent curve</div></div>
    <div class="kpi"><div class="lbl">Centroid Shift</div><div class="val">{ev_shift:.3} px</div><div class="hint">RMS: {c_rms:.3} px (0.11"/px)</div></div>
    <div class="kpi"><div class="lbl">Galactic (l, b)</div><div class="val">{gal_l:.3}&deg;, {gal_b:+.3}&deg;</div><div class="hint">{dist_short}</div></div>
  </div>

  <div class="card">
    <div class="card-hdr">
      <div>
        <h2>Isolated Star Pixel Timeline (Loop)</h2>
        <div class="sub" id="loopSourceLabel">Neighbors stripped &bull; synced to light curve &amp; centroid plot</div>
      </div>
      <div class="btns">
        <button id="loopPlayBtn" class="active" type="button">&#9208; Pause</button>
        <button id="loopSpeedBtn" type="button">1&times;</button>
        <button id="loopModeBtn" type="button">View: Star</button>
      </div>
    </div>
    <div class="loop-stage">
      <div class="loop-player">
        <div class="loop-dual">
          <div class="loop-dual-box">
            <canvas id="pixelLoopCanvas" width="180" height="180"></canvas>
            <span>ROMAN F146 · 15&times;15 px</span>
          </div>
          <div class="loop-dual-box">
            <canvas id="pixelDiffCanvas" width="180" height="180"></canvas>
            <span><b style="color:#ff8450">&#9632; Dim</b> CUR&minus;BASE <b style="color:#5bc5ff">&#9632; Bright</b></span>
          </div>
        </div>
        <svg id="loopCadenceSvg" class="loop-cadence-bar" viewBox="0 0 376 38"></svg>
        <div class="loop-telemetry">
          <span id="loopEpochLbl">T + 0h 00m &bull; Ep 1/{n_ep}</span>
          <span id="loopFluxLbl">1.000&times;</span>
        </div>
        <input id="loopScrubber" type="range" min="0" max="0" value="0" style="width:100%; accent-color:#38bdf8;" />
      </div>
      <div>
        <div class="sub" style="margin-bottom:6px">Epoch Difference Filmstrip (CUR &minus; BASE &bull; click any timestamp)</div>
        <div id="loopFilmstrip" class="filmstrip"></div>
      </div>
    </div>
  </div>

  <div class="grid2">
    <div class="card">
      <div class="card-hdr">
        <h2>Multi-Aperture Roman Light Curve</h2>
        <div class="btns" id="apBtns">
          {primary_ap_btn}
          <button{r25_cls} data-ap="r25">r=2.5 px (Nominal)</button>
          <button{r15_cls} data-ap="r15">r=1.5 px (Core)</button>
          <button{r35_cls} data-ap="r35">r=3.5 px (Wide)</button>
          <button data-ap="all">Overlay All 3</button>
        </div>
      </div>
      <canvas id="lcCanvas" width="760" height="310"></canvas>
      <div class="sub" style="margin-top:8px" id="lcLegend"></div>
    </div>

    <div class="card">
      <div class="card-hdr">
        <h2>3D Milky Way Sightline &amp; Position</h2>
      </div>
      <canvas id="galCanvas" width="420" height="310"></canvas>
      <div class="sub" style="margin-top:8px">{xyz_label}</div>
    </div>
  </div>

  <div id="rgbCard"></div>

  <div class="grid2">
    <div class="card">
      <div class="card-hdr">
        <h2>Catalog Cross-Match &amp; 3D Astrometry</h2>
      </div>
      <table>
        <tr><th>Candidate ID</th><td>{cid}</td></tr>
        <tr><th>Gaia DR3</th><td>{gaia_label}</td></tr>
        <tr><th>AAVSO VSX / OGLE</th><td>{vsx_label}</td></tr>
        <tr><th>2MASS IR</th><td>{twomass_label}</td></tr>
        <tr><th>ICRS (RA, Dec)</th><td>{ra:.7}&deg;, {dec:+.7}&deg; (x={xref:.2}, y={yref:.2})</td></tr>
        <tr><th>Distance (3D)</th><td>{dist_label}</td></tr>
        <tr><th>3D Coordinates</th><td>{xyz_label}</td></tr>
        <tr><th>Morphology</th><td>FWHM={fwhm:.2} px, sharp={sharp:.2}, round={round:.2}, extended={ext}</td></tr>
        <tr><th>Matched By</th><td>{matched_by} (offset {msep:.3}", extracted in {ms:.1} ms)</td></tr>
      </table>
    </div>

    <div class="card">
      <div class="card-hdr">
        <h2>Sub-Pixel Centroid Vetting (&Delta;x, &Delta;y)</h2>
      </div>
      <canvas id="cenCanvas" width="420" height="240"></canvas>
      <div id="stampWrap"></div>
    </div>
  </div>

  <div class="footer">
    Roman Star Analyzer &bull; catalog={cat_short}.. &bull; snapshot={snap_short}.. &bull; archive={archive_dir}
  </div>
</div>

<script>
const D = {safe_json};

let activeApMode = D.apertureUsed || 'r25';
let activeLoopIdx = 0;

function drawLightCurve(mode, highlightIdx = activeLoopIdx) {{
  activeApMode = mode;
  const c = document.getElementById('lcCanvas');
  const ctx = c.getContext('2d');
  const W = c.width, H = c.height;
  ctx.clearRect(0, 0, W, H);
  const pad = {{l: 56, r: 18, t: 18, b: 36}};
  const pts = D.lightCurve || [];
  if (!pts.length) return;

  const xs = pts.map(p => p.hours);
  const xMin = Math.min(...xs), xMax = Math.max(...xs) || 1;
  const series = [];
  if (mode === 'psf' || mode === 'dia') {{
    series.push({{key:'relFluxPrimary', errKey:'relErrPrimary', cleanKey:'dqCleanPrimary', color:'#38bdf8', label:mode.toUpperCase()}});
  }} else {{
    if (mode === 'r25' || mode === 'all') series.push({{key:'relFluxR25', errKey:'relErrR25', cleanKey:'dqCleanR25', color:'#38bdf8', label:'r=2.5px'}});
    if (mode === 'r15' || mode === 'all') series.push({{key:'relFluxR15', errKey:null, cleanKey:'dqCleanR15', color:'#4ade80', label:'r=1.5px'}});
    if (mode === 'r35' || mode === 'all') series.push({{key:'relFluxR35', errKey:null, cleanKey:'dqCleanR35', color:'#fbbf24', label:'r=3.5px'}});
  }}

  let ys = [];
  for (const s of series) for (const p of pts) if (p[s.cleanKey]) ys.push(p[s.key]);
  for (const cs of (D.comparisonStars || []).slice(0, 2)) for (const v of cs.relFluxes) if (v > 0.2 && v < 3) ys.push(v);
  if (!ys.length) ys = [0.9, 1.1];
  let yMin = Math.min(...ys) - 0.03, yMax = Math.max(...ys) + 0.03;
  if (yMax - yMin < 0.08) {{ const m = 0.5*(yMin+yMax); yMin = m - 0.04; yMax = m + 0.04; }}

  const px = x => pad.l + (x - xMin) / Math.max(xMax - xMin, 1e-6) * (W - pad.l - pad.r);
  const py = y => H - pad.b - (y - yMin) / Math.max(yMax - yMin, 1e-6) * (H - pad.t - pad.b);

  // Grid lines
  ctx.strokeStyle = '#1b2744'; ctx.lineWidth = 1;
  ctx.font = '11px ui-monospace, monospace'; ctx.fillStyle = '#8ea2c8';
  for (let i = 0; i <= 4; i++) {{
    const yv = yMin + (yMax - yMin) * i / 4;
    const yy = py(yv);
    ctx.beginPath(); ctx.moveTo(pad.l, yy); ctx.lineTo(W - pad.r, yy); ctx.stroke();
    ctx.fillText(yv.toFixed(3), 8, yy + 4);
  }}
  for (let i = 0; i <= 5; i++) {{
    const xv = xMin + (xMax - xMin) * i / 5;
    const xx = px(xv);
    ctx.beginPath(); ctx.moveTo(xx, pad.t); ctx.lineTo(xx, H - pad.b); ctx.stroke();
    ctx.fillText(xv.toFixed(1) + 'h', xx - 12, H - 12);
  }}

  // Baseline y=1.0
  ctx.strokeStyle = '#334155'; ctx.setLineDash([4, 4]);
  ctx.beginPath(); ctx.moveTo(pad.l, py(1.0)); ctx.lineTo(W - pad.r, py(1.0)); ctx.stroke();
  ctx.setLineDash([]);

  // Comparison stars (faint gray)
  if (mode !== 'all') {{
    for (const cs of (D.comparisonStars || []).slice(0, 3)) {{
      ctx.strokeStyle = 'rgba(148,163,184,0.28)'; ctx.lineWidth = 1.2;
      ctx.beginPath();
      cs.relFluxes.forEach((v, i) => {{
        if (!pts[i]) return;
        const x = px(pts[i].hours), y = py(v);
        i === 0 ? ctx.moveTo(x, y) : ctx.lineTo(x, y);
      }});
      ctx.stroke();
    }}
  }}

  // Target curves
  for (const s of series) {{
    ctx.strokeStyle = s.color; ctx.lineWidth = 2;
    ctx.beginPath();
    let started = false;
    for (const p of pts) {{
      if (!p[s.cleanKey]) continue;
      const x = px(p.hours), y = py(p[s.key]);
      if (!started) {{ ctx.moveTo(x, y); started = true; }} else ctx.lineTo(x, y);
    }}
    ctx.stroke();
    for (const p of pts) {{
      const isClean = Boolean(p[s.cleanKey]);
      const x = px(p.hours), y = py(p[s.key]);
      if (s.errKey && isClean) {{
        ctx.strokeStyle = 'rgba(56,189,248,0.45)'; ctx.lineWidth = 1;
        ctx.beginPath();
        ctx.moveTo(x, py(p[s.key] - p[s.errKey]));
        ctx.lineTo(x, py(p[s.key] + p[s.errKey]));
        ctx.stroke();
      }}
      ctx.fillStyle = isClean ? s.color : '#fb7185';
      ctx.beginPath(); ctx.arc(x, y, isClean ? 3.5 : 4, 0, Math.PI * 2); ctx.fill();
    }}
  }}

  // Live synced playhead cursor from the looping pixel timeline!
  if (highlightIdx >= 0 && highlightIdx < pts.length) {{
    const hp = pts[highlightIdx];
    const hx = px(hp.hours);
    ctx.strokeStyle = 'rgba(251, 191, 36, 0.72)';
    ctx.lineWidth = 1.5;
    ctx.setLineDash([3, 3]);
    ctx.beginPath(); ctx.moveTo(hx, pad.t); ctx.lineTo(hx, H - pad.b); ctx.stroke();
    ctx.setLineDash([]);
    const hy = py(hp.relFluxPrimary ?? hp.relFluxR25);
    ctx.strokeStyle = '#fbbf24';
    ctx.lineWidth = 2;
    ctx.beginPath(); ctx.arc(hx, hy, 7, 0, Math.PI * 2); ctx.stroke();
  }}

  const leg = series.map(s => `<span style="color:${{s.color}}">&#9679; ${{s.label}}</span>`).join(' &nbsp; ')
    + ' &nbsp; <span style="color:#94a3b8">&#8212; Quiet Comparison Stars</span>'
    + ' &nbsp; <span style="color:#fb7185">&#9679; DQ Flagged</span>';
  document.getElementById('lcLegend').innerHTML = leg;
}}

function drawGalactic3D() {{
  const c = document.getElementById('galCanvas');
  const ctx = c.getContext('2d');
  const W = c.width, H = c.height;
  ctx.clearRect(0, 0, W, H);
  const cx = W * 0.5, cy = H * 0.52;
  const maxKpc = 16;
  const scale = Math.min(W, H) * 0.42 / maxKpc;

  // Galactocentric rings (4, 8, 12, 16 kpc)
  ctx.strokeStyle = '#1b2744'; ctx.lineWidth = 1;
  ctx.font = '10px ui-monospace, monospace'; ctx.fillStyle = '#64748b';
  for (const r of [4, 8, 12, 16]) {{
    ctx.beginPath(); ctx.arc(cx, cy, r * scale, 0, Math.PI * 2); ctx.stroke();
    ctx.fillText(r + ' kpc', cx + 4, cy - r * scale + 11);
  }}

  // Galactic Center (0, 0)
  ctx.fillStyle = '#fbbf24';
  ctx.beginPath(); ctx.arc(cx, cy, 5, 0, Math.PI * 2); ctx.fill();
  ctx.fillStyle = '#fde68a'; ctx.fillText('GC (0,0)', cx + 8, cy + 4);

  // Sun at (-8.178 kpc, 0)
  const sx = cx - 8.178 * scale, sy = cy;
  ctx.fillStyle = '#38bdf8';
  ctx.beginPath(); ctx.arc(sx, sy, 4.5, 0, Math.PI * 2); ctx.fill();
  ctx.fillText('Sun', sx - 26, sy - 8);

  // Sightline ray from Sun along Galactic unit vector (u_x, u_y)
  const u = D.coords3d.unitVecGalactic;
  const rayLen = 14 * scale;
  ctx.strokeStyle = 'rgba(74,222,128,0.55)'; ctx.setLineDash([4, 4]); ctx.lineWidth = 1.6;
  ctx.beginPath(); ctx.moveTo(sx, sy); ctx.lineTo(sx + u[0] * rayLen, sy - u[1] * rayLen); ctx.stroke();
  ctx.setLineDash([]);

  // Exact 3D marker if distance is known
  const gxyz = D.coords3d.galactocentricXyzPc;
  if (gxyz) {{
    const tx = cx + (gxyz[0] / 1000) * scale;
    const ty = cy - (gxyz[1] / 1000) * scale;
    ctx.fillStyle = '#4ade80';
    ctx.beginPath(); ctx.arc(tx, ty, 5.5, 0, Math.PI * 2); ctx.fill();
    ctx.fillText(`Target (Z=${{(gxyz[2]/1000).toFixed(2)}} kpc)`, tx + 8, ty + 4);
  }} else {{
    const ex = sx + u[0] * (rayLen * 0.72);
    const ey = sy - u[1] * (rayLen * 0.72);
    ctx.fillStyle = '#4ade80';
    ctx.beginPath(); ctx.arc(ex, ey, 4, 0, Math.PI * 2); ctx.fill();
    ctx.fillText('Sightline (l=' + D.coords3d.galacticLDeg.toFixed(1) + '°)', Math.min(ex + 6, W - 125), ey - 6);
  }}

  ctx.fillStyle = '#8ea2c8';
  ctx.fillText('Top-Down Milky Way Plane (Galactocentric X-Y)', 12, 18);
}}

function drawCentroids(highlightIdx = activeLoopIdx) {{
  const c = document.getElementById('cenCanvas');
  const ctx = c.getContext('2d');
  const W = c.width, H = c.height;
  ctx.clearRect(0, 0, W, H);
  const cx = W / 2, cy = H / 2;
  const pts = (D.lightCurve || []).filter(p => p.dqCleanR25);
  const maxR = Math.max(0.35, ...pts.map(p => Math.hypot(p.dxPx, p.dyPx) * 1.25));
  const sc = (Math.min(W, H) * 0.40) / maxR;

  ctx.strokeStyle = '#1b2744'; ctx.lineWidth = 1;
  ctx.beginPath(); ctx.moveTo(20, cy); ctx.lineTo(W - 20, cy); ctx.moveTo(cx, 20); ctx.lineTo(cx, H - 20); ctx.stroke();
  ctx.strokeStyle = 'rgba(74,222,128,0.35)';
  ctx.beginPath(); ctx.arc(cx, cy, 0.25 * sc, 0, Math.PI * 2); ctx.stroke();
  ctx.font = '10px ui-monospace, monospace'; ctx.fillStyle = '#4ade80';
  ctx.fillText('0.25 px PASS circle', cx + 0.25 * sc * 0.72, cy - 0.25 * sc * 0.72);

  for (const p of pts) {{
    const x = cx + p.dxPx * sc, y = cy - p.dyPx * sc;
    const isEvent = Math.abs(p.relFluxR25 - 1.0) > 0.08;
    ctx.fillStyle = isEvent ? '#fbbf24' : '#38bdf8';
    ctx.beginPath(); ctx.arc(x, y, isEvent ? 4.5 : 3, 0, Math.PI * 2); ctx.fill();
  }}
  const allPts = D.lightCurve || [];
  if (highlightIdx >= 0 && highlightIdx < allPts.length) {{
    const hp = allPts[highlightIdx];
    const hx = cx + hp.dxPx * sc, hy = cy - hp.dyPx * sc;
    ctx.strokeStyle = '#fbbf24'; ctx.lineWidth = 2;
    ctx.beginPath(); ctx.arc(hx, hy, 7, 0, Math.PI * 2); ctx.stroke();
  }}
  ctx.fillStyle = '#8ea2c8';
  ctx.fillText('Blue = baseline | Amber ring = active looping epoch', 12, H - 10);
}}

function drawRgbCutouts() {{
  const cuts = (D.skyCutouts || []).filter(c => c.dataUri || c.url);
  if (!cuts.length) return;
  const host = document.getElementById('rgbCard');
  const hasNative = cuts.some(c => (c.survey || '').startsWith('Roman Native'));
  const cards = cuts.map(c => {{
    const src = c.dataUri || c.url;
    const fov = c.fovArcsec || 45;
    const barArcsec = fov <= 10 ? 2 : (fov <= 25 ? 5 : 10);
    const barPct = Math.min(45, (barArcsec / fov) * 100);
    return `<div class="rgb-box">
      <img src="${{src}}" alt="${{c.survey}}" loading="lazy" />
      <svg class="rgb-reticle" viewBox="0 0 100 100">
        <circle cx="50" cy="50" r="7" fill="none" stroke="#4ade80" stroke-width="1.1" opacity="0.9"/>
        <line x1="50" y1="38" x2="50" y2="42" stroke="#4ade80" stroke-width="1.1" opacity="0.9"/>
        <line x1="50" y1="58" x2="50" y2="62" stroke="#4ade80" stroke-width="1.1" opacity="0.9"/>
        <line x1="38" y1="50" x2="42" y2="50" stroke="#4ade80" stroke-width="1.1" opacity="0.9"/>
        <line x1="58" y1="50" x2="62" y2="50" stroke="#4ade80" stroke-width="1.1" opacity="0.9"/>
        <line x1="7" y1="93" x2="${{(7 + barPct).toFixed(1)}}" y2="93" stroke="#e6eefc" stroke-width="1.6" opacity="0.9"/>
        <text x="7" y="88" fill="#e6eefc" font-size="6.5" font-family="monospace" opacity="0.95">${{barArcsec}}"</text>
        <text x="86" y="13" fill="#e6eefc" font-size="6.5" font-family="monospace" opacity="0.85">N↑</text>
      </svg>
      <div class="rgb-cap"><strong>${{c.survey}}</strong><span>${{c.bandInfo}}</span></div>
    </div>`;
  }}).join('');
  const title = hasNative
    ? 'Native Raw Roman Space Telescope Cutouts (0.11"/px Diffraction-Limited)'
    : 'Live Multi-Survey RGB Sky Cutouts (45" &times; 45" FOV &bull; 0 B Stored Locally)';
  const subtitle = hasNative
    ? 'Raw calibrated Roman float32 ASDF (Lupton asinh stretch) vs. ground survey'
    : 'CDS HiPS2FITS &bull; Green reticle = target ICRS position';
  host.innerHTML = `<div class="card">
    <div class="card-hdr">
      <h2>${{title}}</h2>
      <span class="sub">${{subtitle}}</span>
    </div>
    <div class="rgb-grid">${{cards}}</div>
  </div>`;
}}

function drawStamps() {{
  if (!D.stampSize || !D.stampRef || !D.stampRef.length) return;
  const nonzero = D.stampRef.some(v => Math.abs(v) > 1e-6);
  if (!nonzero) return;
  const wrap = document.getElementById('stampWrap');
  const panels = [
    ['Ref Epoch', D.stampRef],
    ['Min Flux', D.stampMin],
    ['Max Flux', D.stampMax],
    ['Max - Min Diff', D.stampDiff],
  ];
  wrap.innerHTML = '<div class="stamps">' + panels.map((p, i) =>
    `<div class="stamp-box"><canvas id="st${{i}}" width="${{D.stampSize}}" height="${{D.stampSize}}"></canvas><div>${{p[0]}}</div></div>`
  ).join('') + '</div>';
  panels.forEach((p, idx) => {{
    const cv = document.getElementById('st' + idx);
    const ctx = cv.getContext('2d');
    const arr = p[1], sz = D.stampSize;
    const sorted = [...arr].sort((a, b) => a - b);
    const p10 = sorted[Math.floor(sorted.length * 0.10)] ?? 0;
    const p99 = sorted[Math.floor(sorted.length * 0.99)] ?? 1;
    const span = Math.max(p99 - p10, 1e-6);
    const img = ctx.createImageData(sz, sz);
    for (let i = 0; i < arr.length; i++) {{
      const norm = Math.max(0, (arr[i] - p10) / span);
      const t = Math.min(1, Math.asinh(norm * 8) / Math.asinh(8));
      const g = Math.floor(t * 255);
      img.data[i*4] = Math.floor(t * 140);
      img.data[i*4+1] = Math.min(255, Math.floor(g * 0.95));
      img.data[i*4+2] = Math.min(255, Math.floor(t * 255 + 25));
      img.data[i*4+3] = 255;
    }}
    ctx.putImageData(img, 0, 0);
  }});
}}

function initPixelTimelineLoop() {{
  const pts = D.lightCurve || [];
  if (!pts.length) return;
  const sz = (D.stampSize && D.stampSize >= 9) ? D.stampSize : 15;
  const hasRealEpochs = Array.isArray(D.epochStamps) && D.epochStamps.length === pts.length
    && D.epochStamps.some(f => Array.isArray(f) && f.length === sz * sz);
  const realCount = hasRealEpochs
    ? D.epochStamps.filter(f => Array.isArray(f) && f.length === sz * sz).length
    : 0;
  const srcLbl = document.getElementById('loopSourceLabel');
  srcLbl.textContent = realCount === pts.length && pts.length > 0
    ? `Real Roman F146 ${{sz}}x${{sz}} isolated pixel frames (${{realCount}}/${{pts.length}} epochs, outer neighbors suppressed)`
    : realCount > 0
      ? `Mixed timeline: ${{realCount}}/${{pts.length}} real Roman F146 pixel frames + synthetic flux previews for unframed epochs`
      : `Synthetic ${{sz}}x${{sz}} single-star PSF preview from measured Roman flux & (Δx, Δy) (no raw pixel frames archived)`;

  const sig = Math.max(0.75, Math.min(2.2, (D.fwhmPx || 1.9) / 2.35482));
  const half = (sz - 1) / 2;
  const rawFrames = pts.map((pt, ei) => {{
    if (hasRealEpochs && D.epochStamps[ei] && D.epochStamps[ei].length === sz * sz) {{
      return {{ arr: D.epochStamps[ei], real: true }};
    }}
    const f = Number(pt.relFluxPrimary ?? pt.relFluxR25 ?? 1.0);
    const dx = Number(pt.dxPx || 0);
    const dy = Number(pt.dyPx || 0);
    const arr = new Array(sz * sz);
    for (let y = 0; y < sz; y++) {{
      for (let x = 0; x < sz; x++) {{
        const rx = x - half - dx, ry = y - half - dy;
        const r = Math.hypot(rx, ry);
        const mask = r <= 3.6 ? 1.0 : (r >= 5.0 ? 0.0 : 0.5 * (1 + Math.cos(Math.PI * (r - 3.6) / 1.4)));
        arr[y * sz + x] = f * Math.exp(-(rx * rx + ry * ry) / (2 * sig * sig)) * mask;
      }}
    }}
    return {{ arr, real: false }};
  }});

  // Group DQ-clean dithered bursts (< 7.2 min apart) into Visits so co-added real stamps eliminate
  // NO-STAMP flicker AND Roman DQ-flagged dead/masked center-pixel frames never pollute the loop!
  const hasCleanPts = pts.some(p => p && p.dqFlagged !== true && p.dqClean !== false && p.clean !== false);
  const visits = [];
  pts.forEach((pt, ei) => {{
    if (hasCleanPts && (pt.dqFlagged === true || pt.dqClean === false || pt.clean === false)) return;
    const h = Number(pt.hours || 0);
    const prev = visits[visits.length - 1];
    if (prev && Math.abs(h - prev.firstH) <= 0.12) {{
      prev.indices.push(ei);
      prev.pts.push(pt);
      if (rawFrames[ei].real) prev.realArrs.push(rawFrames[ei].arr);
      prev.allArrs.push(rawFrames[ei].arr);
    }} else {{
      visits.push({{
        firstH: h,
        indices: [ei],
        pts: [pt],
        realArrs: rawFrames[ei].real ? [rawFrames[ei].arr] : [],
        allArrs: [rawFrames[ei].arr],
      }});
    }}
  }});
  const visitList = visits.map(v => {{
    const pool = v.realArrs.length ? v.realArrs : v.allArrs;
    const frame = new Array(sz * sz).fill(0);
    pool.forEach(a => {{ for (let k = 0; k < sz * sz; k++) frame[k] += a[k] / pool.length; }});
    const fluxes = v.pts.map(p => Number(p.relFluxPrimary ?? p.relFluxR25 ?? 1.0)).sort((a,b) => a - b);
    return {{
      hours: v.pts.reduce((a, p) => a + Number(p.hours || 0), 0) / v.pts.length,
      relFlux: fluxes[Math.floor(fluxes.length / 2)] || 1.0,
      ditherCount: v.pts.length,
      ditherGlitch: fluxes.length > 1 && (fluxes[fluxes.length - 1] - fluxes[0]) > 0.15,
      repIdx: v.indices[v.indices.length - 1],
      frame,
    }};
  }});
  const frames = visitList.map(v => v.frame);

  let minFluxIdx = 0;
  visitList.forEach((v, i) => {{ if (v.relFlux < visitList[minFluxIdx].relFlux) minFluxIdx = i; }});
  const refFrame = new Array(sz * sz).fill(0);
  const nonDipFrames = frames.filter((_, i) => i !== minFluxIdx);
  const poolFrames = nonDipFrames.length ? nonDipFrames : frames;
  for (let k = 0; k < sz * sz; k++) {{
    const vals = poolFrames.map(fr => fr[k]).sort((a, b) => a - b);
    refFrame[k] = vals[Math.floor(vals.length / 2)] || 0;
  }}
  const allVals = frames.flat().filter(v => Number.isFinite(v));
  const maxVal = Math.max(1e-6, ...allVals);
  let maxDiffVal = 1e-6;
  frames.forEach(fr => {{ for (let k = 0; k < sz * sz; k++) maxDiffVal = Math.max(maxDiffVal, Math.abs(fr[k] - refFrame[k])); }});
  const diffScale = Math.max(maxVal * 0.08, maxDiffVal * 0.72);

  function paintFrame(cv, arr, isDiff) {{
    if (!cv) return;
    const ctx = cv.getContext('2d');
    const W = cv.width, H = cv.height;
    const off = document.createElement('canvas');
    off.width = sz; off.height = sz;
    const octx = off.getContext('2d');
    const img = octx.createImageData(sz, sz);
    for (let i = 0; i < sz * sz; i++) {{
      if (isDiff) {{
        const norm = Math.max(-1, Math.min(1, (arr[i] - refFrame[i]) / diffScale));
        if (norm < 0) {{
          const t = Math.pow(-norm, 0.72);
          img.data[i*4]     = Math.round(14 + t * 241);
          img.data[i*4 + 1] = Math.round(16 + t * 88);
          img.data[i*4 + 2] = Math.round(24 + t * 26);
        }} else {{
          const t = Math.pow(norm, 0.72);
          img.data[i*4]     = Math.round(14 + t * 38);
          img.data[i*4 + 1] = Math.round(16 + t * 175);
          img.data[i*4 + 2] = Math.round(24 + t * 231);
        }}
        img.data[i*4 + 3] = 255;
      }} else {{
        const n = Math.max(0, Math.min(1, Math.pow(Math.max(0, arr[i]) / maxVal, 0.72)));
        img.data[i*4]     = Math.round(6 + n * 249);
        img.data[i*4 + 1] = Math.round(10 + Math.pow(n, 1.05) * 238);
        img.data[i*4 + 2] = Math.round(18 + Math.pow(n, 1.25) * 218);
        img.data[i*4 + 3] = 255;
      }}
    }}
    octx.putImageData(img, 0, 0);
    ctx.imageSmoothingEnabled = false;
    ctx.clearRect(0, 0, W, H);
    ctx.drawImage(off, 0, 0, W, H);
    if (W >= 100) {{
      const cell = W / sz;
      ctx.strokeStyle = 'rgba(255,255,255,0.05)';
      ctx.lineWidth = 1;
      for (let g = 1; g < sz; g++) {{
        ctx.beginPath(); ctx.moveTo(g * cell, 0); ctx.lineTo(g * cell, H); ctx.stroke();
        ctx.beginPath(); ctx.moveTo(0, g * cell); ctx.lineTo(W, g * cell); ctx.stroke();
      }}
      ctx.strokeStyle = 'rgba(124,226,178,0.6)';
      ctx.lineWidth = 1.5;
      ctx.beginPath(); ctx.arc(W/2, H/2, cell * 2.5, 0, Math.PI * 2); ctx.stroke();
    }}
  }}

  const mainCv = document.getElementById('pixelLoopCanvas');
  const diffCv = document.getElementById('pixelDiffCanvas');
  const cadSvg = document.getElementById('loopCadenceSvg');
  const scrub = document.getElementById('loopScrubber');
  const strip = document.getElementById('loopFilmstrip');
  const epLbl = document.getElementById('loopEpochLbl');
  const flLbl = document.getElementById('loopFluxLbl');
  const playBtn = document.getElementById('loopPlayBtn');
  const spdBtn = document.getElementById('loopSpeedBtn');
  const modeBtn = document.getElementById('loopModeBtn');
  if (modeBtn) modeBtn.textContent = 'Strip: Diff';

  scrub.max = Math.max(0, visitList.length - 1);
  let playing = true, speed = 1, stripDiff = true, clockHours = 0, lastRaf = performance.now();
  const totalH = Math.max(0.01, Number(visitList[visitList.length - 1]?.hours || 0));

  function fmtHM(h) {{
    const m = Math.max(0, Math.round(h * 60));
    return `${{Math.floor(m / 60)}}h ${{String(m % 60).padStart(2, '0')}}m`;
  }}

  function renderCadence(vi, clkH) {{
    if (!cadSvg) return;
    const W = 376, pad = 14, tw = W - pad * 2, y = 20;
    const gx = h => pad + Math.max(0, Math.min(1, h / totalH)) * tw;
    const cx = gx(clkH);
    let gaps = '', dots = '';
    visitList.forEach((v, i) => {{
      const x = gx(v.hours);
      const isAct = i === vi, isDip = i === minFluxIdx;
      const col = isAct ? '#fff' : (v.ditherGlitch ? '#ff5c47' : (isDip ? '#ff9b6a' : (i < vi ? '#7ce2b2' : '#586782')));
      if (isAct) dots += `<circle cx="${{x.toFixed(1)}}" cy="${{y}}" r="6" fill="none" stroke="${{isDip ? '#ff9b6a' : '#7ce2b2'}}" stroke-width="1.5"/>`;
      dots += `<circle cx="${{x.toFixed(1)}}" cy="${{y}}" r="${{isAct ? 3.5 : 2.6}}" fill="${{col}}"/>`;
      if (i > 0 && visitList.length <= 12) {{
        const px = gx(visitList[i-1].hours);
        const dm = Math.round((v.hours - visitList[i-1].hours) * 60);
        if (x - px >= 22) gaps += `<text x="${{((px+x)/2).toFixed(1)}}" y="10" text-anchor="middle" fill="${{dm>=60?'#ffcf86':'#7888a3'}}" font-size="8.5" font-family="ui-monospace,monospace">${{dm}}m</text>`;
      }}
    }});
    cadSvg.innerHTML = `<rect x="${{pad}}" y="${{y-2}}" width="${{tw}}" height="4" rx="2" fill="rgba(255,255,255,0.1)"/><rect x="${{pad}}" y="${{y-2}}" width="${{Math.max(0, cx-pad).toFixed(1)}}" height="4" rx="2" fill="#7ce2b2"/>${{gaps}}${{dots}}`;
  }}

  const thumbs = [];
  strip.innerHTML = '';
  visitList.forEach((v, vi) => {{
    const el = document.createElement('div');
    el.className = 'film-frame' + (vi === 0 ? ' active' : '');
    const tc = document.createElement('canvas');
    tc.width = sz; tc.height = sz;
    paintFrame(tc, v.frame, stripDiff);
    const cap = document.createElement('div');
    cap.textContent = `+${{v.hours.toFixed(1)}}h`;
    el.appendChild(tc);
    el.appendChild(cap);
    el.addEventListener('click', () => {{
      playing = false; playBtn.textContent = '▶ Play'; playBtn.classList.remove('active');
      clockHours = v.hours;
      showFrame(vi, clockHours);
    }});
    strip.appendChild(el);
    thumbs.push({{ el, tc }});
  }});

  let activeVisitIdx = 0;
  function showFrame(vi, clkH = null) {{
    activeVisitIdx = vi % visitList.length;
    const v = visitList[activeVisitIdx];
    activeLoopIdx = v.repIdx;
    const ch = clkH !== null ? clkH : v.hours;
    paintFrame(mainCv, v.frame, false);
    paintFrame(diffCv, v.frame, true);
    renderCadence(activeVisitIdx, ch);
    scrub.value = String(activeVisitIdx);
    const dtMin = activeVisitIdx > 0 ? Math.round((v.hours - visitList[activeVisitIdx - 1].hours) * 60) : 0;
    const dTag = v.ditherCount > 1 ? ` · ${{v.ditherCount}}d${{v.ditherGlitch ? '⚠' : '✓'}}` : '';
    epLbl.textContent = activeVisitIdx > 0
      ? `T+${{fmtHM(ch)}} • V${{activeVisitIdx + 1}}/${{visitList.length}}${{dTag}} (+${{dtMin}}m)`
      : `T+${{fmtHM(ch)}} • V1/${{visitList.length}}${{dTag}}`;
    flLbl.textContent = `${{v.relFlux.toFixed(4)}}× (${{(v.relFlux - 1) * 100 >= 0 ? '+' : ''}}${{((v.relFlux - 1) * 100).toFixed(1)}}%)`;
    thumbs.forEach((th, i) => th.el.classList.toggle('active', i === activeVisitIdx));
    drawLightCurve(activeApMode, activeLoopIdx);
    drawCentroids(activeLoopIdx);
  }}

  function stepRealTime(now) {{
    const dtSec = Math.min(0.1, (now - lastRaf) / 1000);
    lastRaf = now;
    if (playing && visitList.length > 1) {{
      const loopSec = 10.5 / speed;
      clockHours = (clockHours + dtSec * (totalH / loopSec)) % (totalH * 1.08);
      const clampedH = Math.min(totalH, clockHours);
      let nextIdx = 0;
      for (let i = 0; i < visitList.length; i++) if (visitList[i].hours <= clampedH + 1e-6) nextIdx = i;
      showFrame(nextIdx, clampedH);
    }}
    requestAnimationFrame(stepRealTime);
  }}

  playBtn.addEventListener('click', () => {{
    playing = !playing;
    playBtn.textContent = playing ? '⏸ Pause' : '▶ Play';
    playBtn.classList.toggle('active', playing);
  }});
  spdBtn.addEventListener('click', () => {{
    speed = speed === 1 ? 2 : (speed === 2 ? 4 : 1);
    spdBtn.textContent = `${{speed}}×`;
  }});
  modeBtn.addEventListener('click', () => {{
    stripDiff = !stripDiff;
    modeBtn.textContent = stripDiff ? 'Strip: Diff' : 'Strip: Star';
    modeBtn.classList.toggle('active', stripDiff);
    thumbs.forEach((th, i) => paintFrame(th.tc, visitList[i].frame, stripDiff));
  }});
  scrub.addEventListener('input', () => {{
    playing = false;
    playBtn.textContent = '▶ Play';
    playBtn.classList.remove('active');
    const idx = Number(scrub.value);
    clockHours = Number(visitList[idx]?.hours || 0);
    showFrame(idx, clockHours);
  }});

  showFrame(0, 0);
  requestAnimationFrame(stepRealTime);
}}

document.getElementById('apBtns').addEventListener('click', e => {{
  const btn = e.target.closest('button');
  if (!btn) return;
  document.querySelectorAll('#apBtns button').forEach(b => b.classList.remove('active'));
  btn.classList.add('active');
  drawLightCurve(btn.dataset.ap, activeLoopIdx);
}});

drawLightCurve(activeApMode, 0);
drawGalactic3D();
drawRgbCutouts();
drawCentroids(0);
drawStamps();
initPixelTimelineLoop();
</script>
</body>
</html>"##,
        primary_title = primary_title,
        cid = d.candidate_id,
        sid = d.star_id,
        j2000 = d.j2000_coord,
        filter_str = filter_str,
        det_str = det_str,
        novelty_color = novelty_color,
        novelty = d.novelty_status,
        class_name = d.classification,
        vetting = d.vetting_status,
        host = d.host_classification,
        ab_mag = d.median_ab_mag,
        amp = d.amplitude_mag,
        n_ep = d.epochs_count,
        span = d.time_span_hours,
        chi2 = d.var_chi2_red,
        eta = d.von_neumann_eta,
        ev_shift = d.event_centroid_shift_px,
        c_rms = d.centroid_rms_px,
        gal_l = d.coords_3d.galactic_l_deg,
        gal_b = d.coords_3d.galactic_b_deg,
        dist_short = d
            .coords_3d
            .distance_pc
            .map(|p| format!("{p:.0} pc"))
            .unwrap_or_else(|| "Sightline only".into()),
        xyz_label = xyz_label,
        gaia_label = gaia_label,
        vsx_label = vsx_label,
        twomass_label = twomass_label,
        ra = d.ra_deg,
        dec = d.dec_deg,
        xref = d.x_ref,
        yref = d.y_ref,
        dist_label = dist_label,
        fwhm = d.fwhm_px,
        sharp = d.sharpness,
        round = d.roundness,
        ext = d.is_extended,
        matched_by = d.matched_by,
        msep = d.match_sep_arcsec,
        ms = d.lookup_elapsed_ms,
        cat_short = cat_short,
        snap_short = snap_short,
        archive_dir = d.archive_dir,
        safe_json = safe_json,
        primary_ap_btn = primary_ap_btn,
        r25_cls = r25_cls,
        r15_cls = r15_cls,
        r35_cls = r35_cls,
    )
}
