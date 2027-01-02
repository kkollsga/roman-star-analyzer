//! Reusable, single-source-of-truth cloud batch orchestration for Roman Space Telescope data.
//!
//! Architecture:
//! - **Zero algorithm duplication:** Every science step (`ingest-l2`, `reanalyze`, `link-movers`,
//!   `find-transients`, `link-visits`, `export-shard`) invokes the exact same compiled
//!   `roman-star-analyzer` Rust binary and shares `crate::batch` S3 discovery/pointing logic.
//! - **Declarative work plans (`CloudWorkPlan` JSON):** Reusable across all Roman commissioning
//!   programs (`1018` LMC Nov 29 & Nov 17, `1054` Bulge, `1043` NGC 6811, `1055` M13) and any
//!   future 2027 science release via `--preset custom --s3-prefix ...`.
//! - **Zero-SSH, cost-safe GCP execution:** Launches a `us-east4` VM (next door to NASA STScI's
//!   `us-east-1` S3 bucket, $0 inbound ingress), caches the compiled Linux release binary in a
//!   regional GCS bucket for 5-second cold starts on future runs, streams progress & thin shards
//!   directly to GCS, enforces a hard `--max-hours` auto-shutdown failsafe, and self-deletes the
//!   VM on completion.

use crate::batch::{
    canonical_survey_sectors, extended_program_sectors, fetch_stsci_s3_keys,
    matches_sector_pointing, select_spaced_urls, SurveySectorSpec,
};
use crate::share::{is_valid_handle, utc_iso_now};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const CLOUD_PLAN_SCHEMA_VERSION: u32 = 1;
pub const STSCI_S3_BASE_URL: &str = "https://stpubdata.s3.amazonaws.com/";
pub const AVG_L2_ASDF_MB: f64 = 207.3;
pub const DEFAULT_GCP_ZONE: &str = "us-east4-a";
pub const DEFAULT_GCP_MACHINE_TYPE: &str = "n2-highcpu-16";
pub const DEFAULT_GCP_DISK_GB: u32 = 200;
pub const DEFAULT_GCP_DISK_TYPE: &str = "pd-balanced";
pub const DEFAULT_MAX_HOURS: u32 = 6;
pub const DEFAULT_CHUNK_SIZE: usize = 32;
pub const DEFAULT_REPO_URL: &str = "https://github.com/kkollsga/roman-star-analyzer.git";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudTarget {
    pub target_id: String,
    pub sector_id: String,
    pub program_id: String,
    pub region_id: String,
    pub detector: String,
    pub filter: String,
    pub tile_gx: u32,
    pub tile_gy: u32,
    pub visit_group: String,
    pub s3_prefix: String,
    pub exposure_urls: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudEstimate {
    pub target_count: usize,
    pub total_exposures: usize,
    pub estimated_download_gb: f64,
    pub estimated_archive_gb: f64,
    pub estimated_wall_hours_us_east4: f64,
    pub estimated_cost_usd_ondemand: f64,
    pub estimated_cost_usd_spot: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudWorkPlan {
    pub schema_version: u32,
    pub plan_id: String,
    pub preset: String,
    pub created_at_utc: String,
    pub contributor: String,
    pub aperture: String,
    pub max_stars: usize,
    pub use_dumo: bool,
    pub top_candidates: usize,
    pub chunk_size: usize,
    pub link_visits: bool,
    /// Enable SpatialZeropointPlane + 4-mode early-pass SysRem + 2D sub-pixel detrending.
    #[serde(default)]
    pub detrend: bool,
    pub targets: Vec<CloudTarget>,
    pub estimate: CloudEstimate,
}

#[derive(Debug, Clone)]
pub struct CloudPlanOptions {
    pub preset: String,
    pub plan_id: Option<String>,
    pub contributor: String,
    pub aperture: String,
    pub max_stars: usize,
    pub use_dumo: bool,
    pub top_candidates: usize,
    pub chunk_size: usize,
    pub max_epochs: usize,
    pub detectors: Vec<String>,
    pub link_visits: bool,
    pub detrend: bool,
    pub custom_s3_prefix: Option<String>,
    pub custom_program_id: Option<String>,
    pub custom_region_id: Option<String>,
    pub custom_filter: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetProgress {
    pub target_id: String,
    pub sector_id: String,
    pub detector: String,
    pub status: String,
    pub exposures_done: usize,
    pub exposures_total: usize,
    pub elapsed_secs: f64,
    pub stars_tracked: Option<usize>,
    pub discoveries_total: Option<usize>,
    pub discoveries_high: Option<usize>,
    pub movers_total: Option<usize>,
    pub transients_total: Option<usize>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudRunProgress {
    pub schema_version: u32,
    pub run_id: String,
    pub plan_id: String,
    pub status: String,
    pub started_at_utc: String,
    pub updated_at_utc: String,
    pub elapsed_secs: f64,
    pub workers: usize,
    pub targets_total: usize,
    pub targets_done: usize,
    pub targets_failed: usize,
    pub exposures_done: usize,
    pub exposures_total: usize,
    pub visit_links_written: usize,
    pub targets: BTreeMap<String, TargetProgress>,
}

#[derive(Debug, Clone)]
pub struct CloudRunOptions {
    pub work_dir: PathBuf,
    pub workers: usize,
    pub resume: bool,
    pub gcs_run_uri: Option<String>,
    pub upload_binary_archives: bool,
    pub prune_local_epochs: bool,
    pub run_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct GcpLaunchOptions {
    pub project: String,
    pub zone: String,
    pub machine_type: String,
    pub disk_gb: u32,
    pub disk_type: String,
    pub workers: usize,
    pub max_hours: u32,
    pub spot: bool,
    pub auto_delete: bool,
    pub upload_binary_archives: bool,
    pub prune_local_epochs: bool,
    pub repo_url: String,
    pub git_ref: String,
    pub bucket: Option<String>,
    pub run_id: Option<String>,
    pub vm_name: Option<String>,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GcpLaunchSummary {
    pub run_id: String,
    pub vm_name: String,
    pub project: String,
    pub zone: String,
    pub machine_type: String,
    pub disk_gb: u32,
    pub spot: bool,
    pub max_hours: u32,
    pub auto_delete: bool,
    pub bucket: String,
    pub gcs_run_uri: String,
    pub plan_id: String,
    pub targets: usize,
    pub total_exposures: usize,
    pub estimate: CloudEstimate,
    pub dry_run: bool,
    pub status_command: String,
    pub fetch_command: String,
    pub destroy_command: String,
}

fn validate_contributor_handle(handle: &str) -> io::Result<()> {
    if is_valid_handle(handle) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Invalid contributor handle '{handle}' (expected 1-24 ASCII letters, digits, _, or -)"),
        ))
    }
}

fn compact_utc_stamp() -> String {
    // Converts `YYYY-MM-DDTHH:MM:SSZ` -> `YYYYMMDD-HHMMSS`
    let iso = utc_iso_now();
    let d: String = iso.chars().filter(|c| c.is_ascii_digit()).collect();
    if d.len() >= 14 {
        format!("{}-{}", &d[0..8], &d[8..14])
    } else {
        format!(
            "{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|x| x.as_secs())
                .unwrap_or(0)
        )
    }
}

/// Validates a safe lowercase/alphanumeric identifier (`a-z`, `A-Z`, `0-9`, `-`, `_`).
pub fn validate_safe_id(label: &str, value: &str, max_len: usize) -> io::Result<()> {
    if value.is_empty() || value.len() > max_len {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{label} '{value}' must be 1..={max_len} characters"),
        ));
    }
    if !value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{label} '{value}' contains unsafe characters (allowed: A-Z, a-z, 0-9, -, _)"),
        ));
    }
    Ok(())
}

/// Validates a GCP resource name (`a-z`, `0-9`, `-`, starting with lowercase letter).
pub fn validate_gcp_name(label: &str, value: &str, max_len: usize) -> io::Result<()> {
    if value.is_empty() || value.len() > max_len {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{label} '{value}' must be 1..={max_len} characters"),
        ));
    }
    let bytes = value.as_bytes();
    if !bytes[0].is_ascii_lowercase()
        || !bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
        || bytes[bytes.len() - 1] == b'-'
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{label} '{value}' must be a valid GCP DNS-safe name (lowercase a-z, 0-9, -)"),
        ));
    }
    Ok(())
}

/// Validates that an exposure URL belongs strictly to NASA STScI's public Roman S3 bucket.
pub fn validate_stsci_exposure_url(url: &str) -> io::Result<()> {
    if !url.starts_with(STSCI_S3_BASE_URL) || !url.ends_with(".asdf") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Untrusted exposure URL '{url}' (must be {STSCI_S3_BASE_URL}...*.asdf)"),
        ));
    }
    let tail = &url[STSCI_S3_BASE_URL.len()..];
    if tail.contains("..")
        || tail.contains('?')
        || tail.contains('#')
        || tail.contains('\\')
        || tail.bytes().any(|b| b.is_ascii_whitespace())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Unsafe characters in exposure URL '{url}'"),
        ));
    }
    Ok(())
}

/// Validates a `gs://bucket/prefix` URI (no whitespace or shell metacharacters).
pub fn validate_gcs_uri(uri: &str) -> io::Result<()> {
    if !uri.starts_with("gs://") || uri.len() <= 5 || uri.contains("..") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Invalid GCS URI '{uri}'"),
        ));
    }
    if !uri[5..]
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Unsafe characters in GCS URI '{uri}'"),
        ));
    }
    Ok(())
}

/// Validates an allowed photometry aperture mode string.
pub fn validate_aperture(aperture: &str) -> io::Result<()> {
    if matches!(aperture, "r15" | "r25" | "r35" | "psf" | "dia") {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Unsupported aperture '{aperture}' (expected r15, r25, r35, psf, or dia)"),
        ))
    }
}

/// Normalizes a detector list (`["wfi04", "WFI05"]` -> `{"WFI04", "WFI05"}`).
pub fn normalize_detector_filter(detectors: &[String]) -> io::Result<BTreeSet<String>> {
    let prof = crate::instrument::InstrumentProfile::roman_wfi();
    let mut set = BTreeSet::new();
    for raw in detectors {
        for part in raw.split(',') {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Some(canonical) = prof.normalize_detector(trimmed) else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "Invalid detector '{part}' for instrument '{}' (expected one of {}..{})",
                        prof.id,
                        prof.detector
                            .detectors
                            .first()
                            .map(String::as_str)
                            .unwrap_or("?"),
                        prof.detector
                            .detectors
                            .last()
                            .map(String::as_str)
                            .unwrap_or("?"),
                    ),
                ));
            };
            set.insert(canonical);
        }
    }
    Ok(set)
}

/// Estimates download volume, archive disk usage, wall-clock duration, and GCP compute cost
/// on a `us-east4` `n2-standard-32` instance (~350 MB/s sustained S3 ingress + parallel reanalysis).
pub fn estimate_cloud_workload(
    targets: &[CloudTarget],
    max_stars: usize,
    workers_hint: usize,
) -> CloudEstimate {
    let target_count = targets.len();
    let total_exposures: usize = targets.iter().map(|t| t.exposure_urls.len()).sum();
    let dl_gb = (total_exposures as f64 * AVG_L2_ASDF_MB) / 1000.0;
    // Uncapped crowded fields (~200k stars) average ~5 MB/epoch compressed; 10k shards ~0.4 MB/epoch.
    let mb_per_epoch = if max_stars == 0 || max_stars > 50_000 {
        5.5
    } else {
        0.5
    };
    let archive_gb = (total_exposures as f64 * mb_per_epoch) / 1000.0;

    // Conservative us-east4 throughput: ~300 MB/s aggregate across parallel workers + ~1.5 s/exp CPU
    // overlap, plus ~55 min reanalyze per 600-epoch uncapped detector distributed across workers.
    let eff_workers = workers_hint.max(1).min(target_count.max(1)).min(18) as f64;
    let dl_hours = (dl_gb * 1000.0) / (300.0 * 3600.0);
    let cpu_ingest_hours = (total_exposures as f64 * 2.5) / (eff_workers * 3600.0);
    let reanalyze_sec_per_exp = if max_stars == 0 || max_stars > 50_000 {
        6.0
    } else {
        0.6
    };
    let reanalyze_hours = (total_exposures as f64 * reanalyze_sec_per_exp) / (eff_workers * 3600.0);
    let overhead_hours = if total_exposures > 0 { 0.12 } else { 0.0 };
    let wall_hours = (dl_hours.max(cpu_ingest_hours) + reanalyze_hours + overhead_hours).max(0.0);

    // n2-standard-32 us-east4: ~$1.75/hr on-demand, ~$0.55/hr Spot; ingress = $0.00.
    let cost_ondemand = wall_hours * 1.75;
    let cost_spot = wall_hours * 0.55;

    CloudEstimate {
        target_count,
        total_exposures,
        estimated_download_gb: (dl_gb * 100.0).round() / 100.0,
        estimated_archive_gb: (archive_gb * 100.0).round() / 100.0,
        estimated_wall_hours_us_east4: (wall_hours * 100.0).round() / 100.0,
        estimated_cost_usd_ondemand: (cost_ondemand * 100.0).round() / 100.0,
        estimated_cost_usd_spot: (cost_spot * 100.0).round() / 100.0,
    }
}

/// Resolves preset sector specs without touching the network (pure, unit-testable).
pub fn resolve_preset_specs(
    opts: &CloudPlanOptions,
) -> io::Result<Vec<(SurveySectorSpec, String)>> {
    let det_filter = normalize_detector_filter(&opts.detectors)?;
    let mut specs: Vec<(SurveySectorSpec, String)> = Vec::new();
    match opts.preset.as_str() {
        "lmc-wfi04-proof" => {
            let nov29 = canonical_survey_sectors(Some("1018"))
                .into_iter()
                .find(|s| s.detector == "WFI04");
            let nov17 = extended_program_sectors("1018_nov17")
                .into_iter()
                .find(|s| s.detector == "WFI04");
            if let Some(s) = nov17 {
                specs.push((s, "lmc_wfi04".to_string()));
            }
            if let Some(s) = nov29 {
                specs.push((s, "lmc_wfi04".to_string()));
            }
        }
        "lmc-nov29-all18" => {
            for s in canonical_survey_sectors(Some("1018")) {
                let vg = format!("lmc_{}", s.detector.to_ascii_lowercase());
                specs.push((s, vg));
            }
        }
        "lmc-full-all18" => {
            for s in extended_program_sectors("1018_nov17") {
                let vg = format!("lmc_{}", s.detector.to_ascii_lowercase());
                specs.push((s, vg));
            }
            for s in canonical_survey_sectors(Some("1018")) {
                let vg = format!("lmc_{}", s.detector.to_ascii_lowercase());
                specs.push((s, vg));
            }
        }
        "ngc6811" => {
            for s in extended_program_sectors("1043") {
                let vg = format!("ngc6811_{}", s.detector.to_ascii_lowercase());
                specs.push((s, vg));
            }
        }
        "m13" => {
            for s in extended_program_sectors("1055") {
                let vg = format!("m13_{}", s.detector.to_ascii_lowercase());
                specs.push((s, vg));
            }
        }
        "gbtds" => {
            for s in canonical_survey_sectors(Some("1054")) {
                let vg = s.sector_id.clone();
                specs.push((s, vg));
            }
        }
        "all-commissioning" => {
            for s in canonical_survey_sectors(Some("1054")) {
                let vg = s.sector_id.clone();
                specs.push((s, vg));
            }
            for s in extended_program_sectors("1018_nov17") {
                let vg = format!("lmc_{}", s.detector.to_ascii_lowercase());
                specs.push((s, vg));
            }
            for s in canonical_survey_sectors(Some("1018")) {
                let vg = format!("lmc_{}", s.detector.to_ascii_lowercase());
                specs.push((s, vg));
            }
        }
        "all-commissioning-plus" => {
            for s in canonical_survey_sectors(Some("1054")) {
                let vg = s.sector_id.clone();
                specs.push((s, vg));
            }
            for s in extended_program_sectors("1018_nov17") {
                let vg = format!("lmc_{}", s.detector.to_ascii_lowercase());
                specs.push((s, vg));
            }
            for s in canonical_survey_sectors(Some("1018")) {
                let vg = format!("lmc_{}", s.detector.to_ascii_lowercase());
                specs.push((s, vg));
            }
            for s in extended_program_sectors("1043") {
                let vg = format!("ngc6811_{}", s.detector.to_ascii_lowercase());
                specs.push((s, vg));
            }
            for s in extended_program_sectors("1055") {
                let vg = format!("m13_{}", s.detector.to_ascii_lowercase());
                specs.push((s, vg));
            }
        }
        "custom" => {
            let prefix = opts
                .custom_s3_prefix
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "--s3-prefix is required when --preset custom",
                    )
                })?;
            if !prefix.starts_with("roman/") || prefix.contains("..") {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("Custom --s3-prefix '{prefix}' must start with 'roman/'"),
                ));
            }
            let prog = opts
                .custom_program_id
                .clone()
                .unwrap_or_else(|| "custom".to_string());
            let region = opts
                .custom_region_id
                .clone()
                .unwrap_or_else(|| "roman-custom".to_string());
            let filter = opts
                .custom_filter
                .clone()
                .unwrap_or_else(|| "F146".to_string())
                .to_ascii_uppercase();
            validate_safe_id("program_id", &prog, 32)?;
            validate_safe_id("region_id", &region, 48)?;
            validate_safe_id("filter", &filter, 16)?;
            let dets: Vec<String> = if det_filter.is_empty() {
                (1..=18).map(|i| format!("WFI{i:02}")).collect()
            } else {
                det_filter.iter().cloned().collect()
            };
            for det in dets {
                let det_lc = det.to_ascii_lowercase();
                let sector_id = format!("{region}_{prog}_{det_lc}");
                let spec = SurveySectorSpec {
                    sector_id: sector_id.clone(),
                    program_id: prog.clone(),
                    region_id: region.clone(),
                    region_name: region.clone(),
                    detector: det.clone(),
                    filter: filter.clone(),
                    tile_gx: 0,
                    tile_gy: 0,
                    s3_prefix: prefix.to_string(),
                    available_epochs: 0,
                };
                specs.push((spec, format!("{region}_{det_lc}")));
            }
        }
        other => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "Unknown cloud preset '{other}' (expected: lmc-wfi04-proof, lmc-nov29-all18, lmc-full-all18, ngc6811, m13, gbtds, custom)"
                ),
            ));
        }
    }

    if !det_filter.is_empty() && opts.preset != "custom" {
        specs.retain(|(s, _)| det_filter.contains(&s.detector));
    }
    if specs.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "No sectors matched the selected preset and --detectors filter",
        ));
    }
    Ok(specs)
}

/// Builds a deterministic, resumable `CloudWorkPlan` by querying NASA STScI S3 once per unique
/// prefix using `crate::batch::fetch_stsci_s3_keys`.
pub fn build_cloud_work_plan(opts: &CloudPlanOptions) -> io::Result<CloudWorkPlan> {
    validate_contributor_handle(&opts.contributor)?;
    validate_aperture(&opts.aperture)?;
    let specs = resolve_preset_specs(opts)?;

    // Fetch each unique S3 prefix only once (saves 17× redundant XML pagination calls!).
    let mut prefix_keys: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (spec, _) in &specs {
        if !prefix_keys.contains_key(&spec.s3_prefix) {
            // Paginate cleanly to completion (IsTruncated=false) even on large multi-product L2 prefixes.
            let keys = fetch_stsci_s3_keys(&spec.s3_prefix, 200)?;
            prefix_keys.insert(spec.s3_prefix.clone(), keys);
        }
    }

    let mut targets = Vec::new();
    for (spec, visit_group) in specs {
        let all_keys = prefix_keys
            .get(&spec.s3_prefix)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let det_pat = format!("_{}_", spec.detector.to_ascii_lowercase());
        let filt_pat = format!("_{}_", spec.filter.to_ascii_lowercase());
        let mut matched: Vec<String> = all_keys
            .iter()
            .filter(|k| {
                let kl = k.to_ascii_lowercase();
                kl.ends_with("_cal.asdf")
                    && kl.contains(&det_pat)
                    && kl.contains(&filt_pat)
                    && (opts.preset == "custom" || matches_sector_pointing(&spec, k))
            })
            .cloned()
            .collect();
        matched.sort();
        matched.dedup();
        if matched.is_empty() {
            continue;
        }
        // Automatically split multi-pointing Roman programs (e.g. NGC 6811 `r0104301..r0104306` or
        // M13 `r0105501/r0105502`, plus future `custom` drops) by 8-char observation prefix
        // (`r<5-prog><2-obs>`) so distinct telescope rolls/pointings stay in separate aligned
        // archives while sharing the SAME `visit_group` for automatic cross-visit linking!
        let split_groups: Vec<(String, Vec<String>)> =
            if spec.program_id != "1054" && spec.program_id != "1018" {
                let mut by_obs: BTreeMap<String, Vec<String>> = BTreeMap::new();
                for k in &matched {
                    let fname = k.rsplit('/').next().unwrap_or(k);
                    let obs_tag = if fname.len() >= 8 && fname.starts_with('r') {
                        fname[6..8].to_string()
                    } else {
                        "00".to_string()
                    };
                    by_obs.entry(obs_tag).or_default().push(k.clone());
                }
                if by_obs.len() >= 2 {
                    let mut out = Vec::new();
                    for (obs_tag, keys) in by_obs {
                        if keys.len() < crate::share::DEFAULT_MIN_EPOCHS_PER_SECTOR {
                            continue;
                        }
                        let visit_sid = make_visit_sector_id(&spec.sector_id, &obs_tag);
                        out.push((visit_sid, keys));
                    }
                    if out.is_empty() {
                        vec![(spec.sector_id.clone(), matched)]
                    } else {
                        out
                    }
                } else {
                    vec![(spec.sector_id.clone(), matched)]
                }
            } else {
                vec![(spec.sector_id.clone(), matched)]
            };

        for (target_sid, keys) in split_groups {
            let urls = if opts.max_epochs > 0 && keys.len() > opts.max_epochs {
                select_spaced_urls(&keys, opts.max_epochs)
            } else {
                keys.into_iter()
                    .map(|k| format!("{STSCI_S3_BASE_URL}{k}"))
                    .collect()
            };
            for u in &urls {
                validate_stsci_exposure_url(u)?;
            }
            targets.push(CloudTarget {
                target_id: target_sid.clone(),
                sector_id: target_sid,
                program_id: spec.program_id.clone(),
                region_id: spec.region_id.clone(),
                detector: spec.detector.clone(),
                filter: spec.filter.clone(),
                tile_gx: spec.tile_gx,
                tile_gy: spec.tile_gy,
                visit_group: visit_group.clone(),
                s3_prefix: spec.s3_prefix.clone(),
                exposure_urls: urls,
            });
        }
    }

    if targets.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "No matching STScI S3 *_cal.asdf exposures found for the requested preset/prefix",
        ));
    }

    let plan_id = opts
        .plan_id
        .clone()
        .unwrap_or_else(|| format!("{}-{}", opts.preset, compact_utc_stamp()));
    validate_safe_id("plan_id", &plan_id, 64)?;
    let estimate = estimate_cloud_workload(&targets, opts.max_stars, 16);

    Ok(CloudWorkPlan {
        schema_version: CLOUD_PLAN_SCHEMA_VERSION,
        plan_id,
        preset: opts.preset.clone(),
        created_at_utc: utc_iso_now(),
        contributor: opts.contributor.clone(),
        aperture: opts.aperture.clone(),
        max_stars: opts.max_stars,
        use_dumo: opts.use_dumo,
        top_candidates: opts.top_candidates,
        chunk_size: opts.chunk_size.max(1),
        link_visits: opts.link_visits,
        detrend: opts.detrend,
        targets,
        estimate,
    })
}

/// Builds a handle-safe (`<= 24` ASCII chars) per-visit sector ID from `base_sector_id` and
/// a 2-digit Roman observation tag (e.g. `m13_1055_wfi01` + `"02"` -> `m13_1055_v02_wfi01`).
pub fn make_visit_sector_id(base_sector_id: &str, obs_tag: &str) -> String {
    let tag: String = obs_tag
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(3)
        .collect();
    let vseg = format!("v{tag}");
    let candidate = if let Some(pos) = base_sector_id.rfind("_wfi") {
        format!(
            "{}_{}{}",
            &base_sector_id[..pos],
            vseg,
            &base_sector_id[pos..]
        )
    } else {
        format!("{base_sector_id}_{vseg}")
    };
    if candidate.len() <= 24 {
        candidate
    } else {
        // Compact safely to <= 24 chars while keeping detector suffix intact.
        if let Some(pos) = base_sector_id.rfind("_wfi") {
            let det = &base_sector_id[pos..];
            let keep = 24usize.saturating_sub(det.len() + vseg.len() + 1);
            format!("{}_{}{}", &base_sector_id[..keep.min(pos)], vseg, det)
        } else {
            candidate.chars().take(24).collect()
        }
    }
}

/// Splits a `CloudWorkPlan` into `shards` balanced sub-plans for parallel multi-VM execution
/// using Longest-Processing-Time-first (LPT) bin packing by `visit_group`. Paired multi-visit
/// targets (e.g. Nov 17 + Nov 29 on the same detector) are guaranteed to stay on the same VM so
/// cross-visit linking (`link-visits`) runs automatically without inter-VM data movement.
pub fn split_work_plan_for_fleet(plan: &CloudWorkPlan, shards: usize) -> Vec<CloudWorkPlan> {
    let mut by_group: BTreeMap<String, Vec<CloudTarget>> = BTreeMap::new();
    for t in &plan.targets {
        by_group
            .entry(t.visit_group.clone())
            .or_default()
            .push(t.clone());
    }
    // Weight each visit_group by analysis-adjusted compute cost (`ep * (1 + ln(ep/64)+)`) so
    // heavy 648-1468 ep targets spread evenly across VMs rather than creating tail stragglers.
    let mut groups: Vec<(u64, String, Vec<CloudTarget>)> = by_group
        .into_iter()
        .map(|(vg, ts)| {
            let weight: u64 = ts
                .iter()
                .map(|t| {
                    let ep = t.exposure_urls.len() as f64;
                    let mult = 1.0 + (ep / 64.0).ln().max(0.0);
                    (ep * mult * 100.0).round() as u64
                })
                .sum();
            (weight, vg, ts)
        })
        .collect();
    groups.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let n = shards.max(1).min(groups.len().max(1));
    let mut bins: Vec<(u64, Vec<CloudTarget>)> = (0..n).map(|_| (0, Vec::new())).collect();
    for (weight, _vg, mut ts) in groups {
        let best_idx = bins
            .iter()
            .enumerate()
            .min_by_key(|&(i, (load, _))| (*load, i))
            .map(|(i, _)| i)
            .unwrap_or(0);
        bins[best_idx].0 += weight;
        bins[best_idx].1.append(&mut ts);
    }

    bins.into_iter()
        .enumerate()
        .filter(|(_, (_, ts))| !ts.is_empty())
        .map(|(i, (_, ts))| {
            let shard_id = format!("{}-s{:02}", plan.plan_id, i + 1);
            let estimate = estimate_cloud_workload(&ts, plan.max_stars, 16);
            CloudWorkPlan {
                schema_version: plan.schema_version,
                plan_id: shard_id.chars().take(64).collect(),
                preset: plan.preset.clone(),
                created_at_utc: plan.created_at_utc.clone(),
                contributor: plan.contributor.clone(),
                aperture: plan.aperture.clone(),
                max_stars: plan.max_stars,
                use_dumo: plan.use_dumo,
                top_candidates: plan.top_candidates,
                chunk_size: plan.chunk_size,
                link_visits: plan.link_visits,
                detrend: plan.detrend,
                targets: ts,
                estimate,
            }
        })
        .collect()
}

pub fn load_cloud_work_plan(path: &Path) -> io::Result<CloudWorkPlan> {
    let bytes = fs::read(path)?;
    let plan: CloudWorkPlan = serde_json::from_slice(&bytes).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Invalid cloud plan: {e}"),
        )
    })?;
    if plan.schema_version != CLOUD_PLAN_SCHEMA_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Unsupported cloud plan schemaVersion={}",
                plan.schema_version
            ),
        ));
    }
    validate_safe_id("plan_id", &plan.plan_id, 64)?;
    validate_contributor_handle(&plan.contributor)?;
    validate_aperture(&plan.aperture)?;
    for t in &plan.targets {
        validate_safe_id("target_id", &t.target_id, 64)?;
        validate_safe_id("sector_id", &t.sector_id, 64)?;
        validate_safe_id("region_id", &t.region_id, 48)?;
        for u in &t.exposure_urls {
            validate_stsci_exposure_url(u)?;
        }
    }
    Ok(plan)
}

fn write_json_atomic<T: Serialize>(path: &Path, val: &T) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!(
        "tmp.{}.{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let data = serde_json::to_vec_pretty(val)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    fs::write(&tmp, data)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn gcs_cp(src: &str, dst: &str, recursive: bool) -> io::Result<()> {
    let mut cmd = Command::new("gcloud");
    cmd.args(["storage", "cp"]);
    if recursive {
        cmd.arg("-r");
    }
    cmd.args([src, dst]);
    let out = cmd.output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "gcloud storage cp {src} -> {dst} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(())
}

fn sync_progress_to_gcs(progress_path: &Path, gcs_run_uri: Option<&str>) {
    if let Some(uri) = gcs_run_uri {
        let dst = format!("{}/progress.json", uri.trim_end_matches('/'));
        let _ = gcs_cp(&progress_path.to_string_lossy(), &dst, false);
    }
}

fn run_self_cli(
    exe: &Path,
    args: &[String],
    log_file: &Path,
    threads_per_worker: usize,
    prefetch_workers: usize,
) -> io::Result<()> {
    let f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_file)?;
    let f_err = f.try_clone()?;
    let status = Command::new(exe)
        .args(args)
        .env("ROMAN_THREADS", threads_per_worker.max(1).to_string())
        .env(
            "ROMAN_PREFETCH_WORKERS",
            prefetch_workers.clamp(1, 8).to_string(),
        )
        .stdout(Stdio::from(f))
        .stderr(Stdio::from(f_err))
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "{} {:?} exited with {} (see {})",
            exe.display(),
            args.first().map(String::as_str).unwrap_or(""),
            status,
            log_file.display()
        )));
    }
    Ok(())
}

fn count_manifest_epochs(archive_dir: &Path) -> usize {
    let Ok(raw) = fs::read(archive_dir.join("manifest.json")) else {
        return 0;
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&raw) else {
        return 0;
    };
    v.get("epochs")
        .and_then(|e| e.as_array())
        .map(|a| a.len())
        .unwrap_or(0)
}

/// Live exposure counter that inspects `epochs/*.rce3.lz4` files written atomically after every
/// exposure (so telemetry updates exposure-by-exposure instead of only at chunk boundaries).
fn count_archive_epochs_live(archive_dir: &Path) -> usize {
    let ep_dir = archive_dir.join("epochs");
    let file_cnt = fs::read_dir(&ep_dir)
        .ok()
        .map(|rd| {
            rd.flatten()
                .filter(|e| {
                    e.file_name()
                        .to_str()
                        .is_some_and(|n| n.ends_with(".rce3.lz4"))
                })
                .count()
        })
        .unwrap_or(0);
    file_cnt.max(count_manifest_epochs(archive_dir))
}

#[derive(Debug, Default, Clone, Copy)]
struct TargetMetrics {
    stars: Option<usize>,
    discoveries_total: Option<usize>,
    discoveries_high: Option<usize>,
    movers_total: Option<usize>,
    transients_total: Option<usize>,
}

fn read_target_metrics(archive_dir: &Path) -> TargetMetrics {
    let stars = fs::read(archive_dir.join("manifest.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v.get("masterStarsCount").and_then(|x| x.as_u64()))
        .map(|x| x as usize);

    let (discoveries_total, discoveries_high) =
        fs::read(archive_dir.join("analysis").join("proof_packets.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Vec<serde_json::Value>>(&b).ok())
            .map(|arr| {
                let high = arr
                    .iter()
                    .filter(|p| p.get("confidence").and_then(|c| c.as_str()) == Some("HIGH"))
                    .count();
                (Some(arr.len()), Some(high))
            })
            .unwrap_or((None, None));

    let movers_total = fs::read(archive_dir.join("analysis").join("movers.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v.get("tracks").and_then(|t| t.as_array()).map(|a| a.len()));

    let transients_total = fs::read(archive_dir.join("analysis").join("new_sources.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v.get("sources").and_then(|t| t.as_array()).map(|a| a.len()));

    TargetMetrics {
        stars,
        discoveries_total,
        discoveries_high,
        movers_total,
        transients_total,
    }
}

/// Executes a `CloudWorkPlan` with bounded parallelism, chunked resumable ingestion, automatic
/// cross-visit linking, live `progress.json` telemetry, and optional GCS incremental upload.
pub fn run_cloud_work_plan(
    plan: &CloudWorkPlan,
    opts: &CloudRunOptions,
) -> io::Result<CloudRunProgress> {
    if let Some(ref uri) = opts.gcs_run_uri {
        validate_gcs_uri(uri)?;
    }
    let exe = std::env::current_exe()?;
    fs::create_dir_all(&opts.work_dir)?;
    let archives_root = opts.work_dir.join("archives");
    let exports_root = opts.work_dir.join("exports");
    let logs_root = opts.work_dir.join("logs");
    let links_root = opts.work_dir.join("visit_links");
    fs::create_dir_all(&archives_root)?;
    fs::create_dir_all(&exports_root)?;
    fs::create_dir_all(&logs_root)?;
    fs::create_dir_all(&links_root)?;

    let run_id = opts
        .run_id
        .clone()
        .unwrap_or_else(|| format!("{}-{}", plan.plan_id, compact_utc_stamp()));
    validate_safe_id("run_id", &run_id, 80)?;

    let n_cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let workers = if opts.workers > 0 {
        opts.workers.min(plan.targets.len().max(1))
    } else {
        (n_cpus / 2).max(1).min(plan.targets.len().max(1)).min(18)
    };

    let t0 = Instant::now();
    let progress_path = opts.work_dir.join("progress.json");
    let mut initial_targets = BTreeMap::new();
    let total_exposures: usize = plan.targets.iter().map(|t| t.exposure_urls.len()).sum();
    for t in &plan.targets {
        initial_targets.insert(
            t.target_id.clone(),
            TargetProgress {
                target_id: t.target_id.clone(),
                sector_id: t.sector_id.clone(),
                detector: t.detector.clone(),
                status: "pending".to_string(),
                exposures_done: 0,
                exposures_total: t.exposure_urls.len(),
                elapsed_secs: 0.0,
                stars_tracked: None,
                discoveries_total: None,
                discoveries_high: None,
                movers_total: None,
                transients_total: None,
                error: None,
            },
        );
    }

    let state = Arc::new(Mutex::new(CloudRunProgress {
        schema_version: CLOUD_PLAN_SCHEMA_VERSION,
        run_id: run_id.clone(),
        plan_id: plan.plan_id.clone(),
        status: "running".to_string(),
        started_at_utc: utc_iso_now(),
        updated_at_utc: utc_iso_now(),
        elapsed_secs: 0.0,
        workers,
        targets_total: plan.targets.len(),
        targets_done: 0,
        targets_failed: 0,
        exposures_done: 0,
        exposures_total: total_exposures,
        visit_links_written: 0,
        targets: initial_targets,
    }));

    {
        let st = state.lock().unwrap();
        write_json_atomic(&progress_path, &*st)?;
        sync_progress_to_gcs(&progress_path, opts.gcs_run_uri.as_deref());
    }

    let cursor = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let targets = Arc::new(plan.targets.clone());
    let plan_arc = Arc::new(plan.clone());
    let gcs_uri_arc = Arc::new(opts.gcs_run_uri.clone());
    let prefetch_per_worker = if workers <= 4 { 8 } else { 4 };
    let active_workers = Arc::new(std::sync::atomic::AtomicUsize::new(workers));
    // Serialize heavy `reanalyze` passes per VM while granting all `n_cpus` cores to the active
    // analyzer: prevents Linux OOM (`SIGKILL`) on 16 GiB Spot VMs when multiple dense LMC chips
    // finish ingestion simultaneously while sibling workers keep ingesting from S3 in parallel!
    let reanalyze_gate = Arc::new(Mutex::new(()));

    std::thread::scope(|s| {
        // Live 20-second exposure-level heartbeat so `gcp-status` shows smooth real-time progress.
        {
            let active_hb = Arc::clone(&active_workers);
            let state_hb = Arc::clone(&state);
            let targets_hb = Arc::clone(&targets);
            let archives_hb = archives_root.clone();
            let progress_hb = progress_path.clone();
            let gcs_hb = Arc::clone(&gcs_uri_arc);
            s.spawn(move || {
                while active_hb.load(std::sync::atomic::Ordering::Relaxed) > 0 {
                    for _ in 0..20 {
                        if active_hb.load(std::sync::atomic::Ordering::Relaxed) == 0 {
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_secs(1));
                    }
                    let mut changed = false;
                    {
                        let mut st = state_hb.lock().unwrap();
                        for t in targets_hb.iter() {
                            if let Some(tp) = st.targets.get_mut(&t.target_id) {
                                if tp.status == "ingesting" {
                                    let live =
                                        count_archive_epochs_live(&archives_hb.join(&t.target_id))
                                            .min(tp.exposures_total);
                                    if live != tp.exposures_done {
                                        tp.exposures_done = live;
                                        changed = true;
                                    }
                                }
                            }
                        }
                        st.exposures_done = st.targets.values().map(|x| x.exposures_done).sum();
                        st.elapsed_secs = (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0;
                        st.updated_at_utc = utc_iso_now();
                        let _ = write_json_atomic(&progress_hb, &*st);
                    }
                    if changed || gcs_hb.is_some() {
                        sync_progress_to_gcs(&progress_hb, gcs_hb.as_deref());
                    }
                }
            });
        }

        for _ in 0..workers {
            let active_w = Arc::clone(&active_workers);
            let reanalyze_gate = Arc::clone(&reanalyze_gate);
            let cursor = Arc::clone(&cursor);
            let targets = Arc::clone(&targets);
            let plan = Arc::clone(&plan_arc);
            let state = Arc::clone(&state);
            let gcs_uri = Arc::clone(&gcs_uri_arc);
            let exe = exe.clone();
            let archives_root = archives_root.clone();
            let exports_root = exports_root.clone();
            let logs_root = logs_root.clone();
            let progress_path = progress_path.clone();
            let resume = opts.resume;
            let upload_bins = opts.upload_binary_archives;
            let prune_epochs = opts.prune_local_epochs;

            s.spawn(move || {
                loop {
                    let idx = cursor.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if idx >= targets.len() {
                        break;
                    }
                    let target = &targets[idx];
                    let t_start = Instant::now();
                    let archive_dir = archives_root.join(&target.target_id);
                    let export_dir = exports_root.join(&target.sector_id).join(&plan.contributor);
                    let done_marker = export_dir.join(".cloud_target_done");
                    let log_file = logs_root.join(format!("{}.log", target.target_id));

                    let update_state =
                        |status_str: &str,
                         done_ep: usize,
                         metrics: Option<TargetMetrics>,
                         err: Option<String>| {
                            let mut st = state.lock().unwrap();
                            if let Some(tp) = st.targets.get_mut(&target.target_id) {
                                tp.status = status_str.to_string();
                                tp.exposures_done = done_ep;
                                tp.elapsed_secs =
                                    (t_start.elapsed().as_secs_f64() * 10.0).round() / 10.0;
                                if let Some(m) = metrics {
                                    tp.stars_tracked = m.stars;
                                    tp.discoveries_total = m.discoveries_total;
                                    tp.discoveries_high = m.discoveries_high;
                                    tp.movers_total = m.movers_total;
                                    tp.transients_total = m.transients_total;
                                }
                                tp.error = err;
                            }
                            st.targets_done =
                                st.targets.values().filter(|x| x.status == "done").count();
                            st.targets_failed =
                                st.targets.values().filter(|x| x.status == "failed").count();
                            st.exposures_done = st.targets.values().map(|x| x.exposures_done).sum();
                            st.elapsed_secs = (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0;
                            st.updated_at_utc = utc_iso_now();
                            let _ = write_json_atomic(&progress_path, &*st);
                            sync_progress_to_gcs(&progress_path, gcs_uri.as_deref());
                        };

                    if resume && done_marker.is_file() {
                        let ep_n =
                            count_manifest_epochs(&archive_dir).max(target.exposure_urls.len());
                        let m = read_target_metrics(&archive_dir);
                        update_state("done", ep_n, Some(m), None);
                        continue;
                    }

                    let target_result: io::Result<()> = (|| {
                        fs::create_dir_all(&archive_dir)?;
                        let chunk_size = plan.chunk_size.max(1);
                        for chunk in target.exposure_urls.chunks(chunk_size) {
                            let ep_now = count_archive_epochs_live(&archive_dir);
                            update_state("ingesting", ep_now, None, None);
                            let mut args = vec![
                                "ingest-l2".to_string(),
                                "--archive".to_string(),
                                archive_dir.to_string_lossy().to_string(),
                                "--max-stars".to_string(),
                                plan.max_stars.to_string(),
                                "--aperture".to_string(),
                                plan.aperture.clone(),
                                "--top-candidates".to_string(),
                                plan.top_candidates.to_string(),
                                "--no-analyze".to_string(),
                            ];
                            if !plan.use_dumo {
                                args.push("--no-dumo".to_string());
                            }
                            args.extend(chunk.iter().cloned());
                            let dyn_threads = (n_cpus
                                / active_w.load(std::sync::atomic::Ordering::Relaxed).max(1))
                            .max(1);
                            run_self_cli(&exe, &args, &log_file, dyn_threads, prefetch_per_worker)?;
                        }

                        let ep_after = count_manifest_epochs(&archive_dir);
                        update_state("analyzing", ep_after, None, None);
                        let mut reanalyze_args = vec![
                            "reanalyze".to_string(),
                            "--archive".to_string(),
                            archive_dir.to_string_lossy().to_string(),
                            "--aperture".to_string(),
                            plan.aperture.clone(),
                            "--top-candidates".to_string(),
                            plan.top_candidates.to_string(),
                        ];
                        if plan.detrend {
                            reanalyze_args.push("--detrend".to_string());
                        }
                        let _reanalyze_guard =
                            reanalyze_gate.lock().unwrap_or_else(|e| e.into_inner());
                        run_self_cli(
                            &exe,
                            &reanalyze_args,
                            &log_file,
                            n_cpus.max(1),
                            prefetch_per_worker,
                        )?;
                        drop(_reanalyze_guard);
                        // Note: `reanalyze` already executes `link_movers_from_archive` and
                        // `find_new_source_transients` with `write_outputs = true`.
                        update_state("exporting", ep_after, None, None);
                        if let Some(parent) = export_dir.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        let dyn_threads_exp = (n_cpus
                            / active_w.load(std::sync::atomic::Ordering::Relaxed).max(1))
                        .max(1);
                        run_self_cli(
                            &exe,
                            &[
                                "export-shard".to_string(),
                                "--archive".to_string(),
                                archive_dir.to_string_lossy().to_string(),
                                "--out".to_string(),
                                export_dir.to_string_lossy().to_string(),
                                "--contributor".to_string(),
                                plan.contributor.clone(),
                                "--sector-id".to_string(),
                                target.sector_id.clone(),
                                "--region-id".to_string(),
                                target.region_id.clone(),
                                "--tile-gx".to_string(),
                                target.tile_gx.to_string(),
                                "--tile-gy".to_string(),
                                target.tile_gy.to_string(),
                                "--force".to_string(),
                                "--thin".to_string(),
                            ],
                            &log_file,
                            dyn_threads_exp,
                            prefetch_per_worker,
                        )?;

                        // Upload thin JSON artifacts immediately to GCS (plus optional compressed binary tarball).
                        if let Some(ref uri) = *gcs_uri {
                            let base = uri.trim_end_matches('/');
                            let thin_dst = format!(
                                "{base}/exports/{}/{}/",
                                target.sector_id, plan.contributor
                            );
                            for rel in ["manifest.json", "contribution.json"] {
                                let p = export_dir.join(rel);
                                if p.is_file() {
                                    gcs_cp(
                                        &p.to_string_lossy(),
                                        &format!("{thin_dst}{rel}"),
                                        false,
                                    )?;
                                }
                            }
                            let analysis_dir = export_dir.join("analysis");
                            if analysis_dir.is_dir() {
                                // Gzip-compress large `proof_packets.json` (> 20 MiB) on deep
                                // 648-1468 epoch chips (~10x smaller & faster GCS upload).
                                let pp_path = analysis_dir.join("proof_packets.json");
                                if let Ok(md) = fs::metadata(&pp_path) {
                                    if md.len() > 20 * 1024 * 1024 {
                                        if let Ok(raw) = fs::read(&pp_path) {
                                            use flate2::write::GzEncoder;
                                            use flate2::Compression;
                                            use std::io::Write;
                                            let gz_path =
                                                analysis_dir.join("proof_packets.json.gz");
                                            if let Ok(f) = fs::File::create(&gz_path) {
                                                let mut enc =
                                                    GzEncoder::new(f, Compression::fast());
                                                if enc.write_all(&raw).is_ok()
                                                    && enc.finish().is_ok()
                                                {
                                                    let _ = fs::remove_file(&pp_path);
                                                } else {
                                                    let _ = fs::remove_file(&gz_path);
                                                }
                                            }
                                        }
                                    }
                                }
                                gcs_cp(
                                    &analysis_dir.to_string_lossy(),
                                    &format!("{thin_dst}analysis"),
                                    true,
                                )?;
                            }
                            if upload_bins {
                                let tar_path =
                                    archives_root.join(format!("{}.tar.gz", target.target_id));
                                let tar_status = Command::new("tar")
                                    .args([
                                        "-czf",
                                        &tar_path.to_string_lossy(),
                                        "-C",
                                        &archives_root.to_string_lossy(),
                                        &target.target_id,
                                    ])
                                    .status()?;
                                if tar_status.success() && tar_path.is_file() {
                                    gcs_cp(
                                        &tar_path.to_string_lossy(),
                                        &format!("{base}/archives/{}.tar.gz", target.target_id),
                                        false,
                                    )?;
                                    let _ = fs::remove_file(&tar_path);
                                }
                            }
                            if prune_epochs && !plan.link_visits {
                                let _ = fs::remove_dir_all(archive_dir.join("epochs"));
                                let _ = fs::remove_dir_all(export_dir.join("epochs"));
                            }
                        }

                        fs::write(&done_marker, utc_iso_now())?;
                        Ok(())
                    })();

                    let ep_final = count_manifest_epochs(&archive_dir);
                    let metrics = read_target_metrics(&archive_dir);
                    match target_result {
                        Ok(()) => update_state("done", ep_final, Some(metrics), None),
                        Err(e) => {
                            update_state("failed", ep_final, Some(metrics), Some(e.to_string()))
                        }
                    }
                }
                active_w.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            });
        }
    });

    // Cross-visit linking across paired targets sharing `visit_group` (e.g. Nov 17 + Nov 29 on same chip).
    let mut links_written = 0usize;
    if plan.link_visits {
        let mut by_group: BTreeMap<String, Vec<&CloudTarget>> = BTreeMap::new();
        for t in &plan.targets {
            by_group.entry(t.visit_group.clone()).or_default().push(t);
        }
        for (group, group_targets) in by_group {
            if group_targets.len() < 2 {
                continue;
            }
            let dirs: Vec<PathBuf> = group_targets
                .iter()
                .map(|t| archives_root.join(&t.target_id))
                .filter(|d| d.join("manifest.json").is_file())
                .collect();
            if dirs.len() < 2 {
                continue;
            }
            let out_json = links_root.join(format!("{group}_crossvisit.json"));
            let link_log = logs_root.join(format!("link_{group}.log"));
            let mut args = vec![
                "link-visits".to_string(),
                "--archive-a".to_string(),
                dirs[0].to_string_lossy().to_string(),
                "--archive-b".to_string(),
                dirs[1].to_string_lossy().to_string(),
                "--out-json".to_string(),
                out_json.to_string_lossy().to_string(),
            ];
            for extra in &dirs[2..] {
                args.push("--extra-archive".to_string());
                args.push(extra.to_string_lossy().to_string());
            }
            if run_self_cli(&exe, &args, &link_log, n_cpus, 1).is_ok() && out_json.is_file() {
                links_written += 1;
                if let Some(ref uri) = opts.gcs_run_uri {
                    let dst = format!(
                        "{}/visit_links/{group}_crossvisit.json",
                        uri.trim_end_matches('/')
                    );
                    let _ = gcs_cp(&out_json.to_string_lossy(), &dst, false);
                }
            }
        }
    }

    let mut final_prog = state.lock().unwrap().clone();
    final_prog.visit_links_written = links_written;
    final_prog.elapsed_secs = (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    final_prog.updated_at_utc = utc_iso_now();
    final_prog.status = if final_prog.targets_failed == 0 {
        "completed".to_string()
    } else if final_prog.targets_done > 0 {
        "completed_with_errors".to_string()
    } else {
        "failed".to_string()
    };

    write_json_atomic(&progress_path, &final_prog)?;
    let report_path = opts.work_dir.join("cloud_run_report.json");
    write_json_atomic(&report_path, &final_prog)?;
    if let Some(ref uri) = opts.gcs_run_uri {
        let base = uri.trim_end_matches('/');
        let _ = gcs_cp(
            &progress_path.to_string_lossy(),
            &format!("{base}/progress.json"),
            false,
        );
        let _ = gcs_cp(
            &report_path.to_string_lossy(),
            &format!("{base}/cloud_run_report.json"),
            false,
        );
        let _ = gcs_cp(&logs_root.to_string_lossy(), &format!("{base}/logs"), true);
    }

    Ok(final_prog)
}

/// Renders a zero-SSH, self-cleaning Ubuntu startup script for GCP Compute Engine.
/// Reuses cached Linux release binaries in GCS (`gs://<bucket>/bin/<git_ref>-linux-x86_64/`)
/// so repeat launches start processing in ~5 seconds, enforces a hard `shutdown -h` cap,
/// runs `roman-star-analyzer cloud run`, and optionally self-deletes the VM when done.
pub fn render_gcp_startup_script(
    bucket: &str,
    run_id: &str,
    vm_name: &str,
    project: &str,
    zone: &str,
    opts: &GcpLaunchOptions,
) -> io::Result<String> {
    validate_gcp_name("bucket", bucket, 63)?;
    validate_safe_id("run_id", run_id, 80)?;
    validate_gcp_name("vm_name", vm_name, 63)?;
    validate_gcp_name("project", project, 63)?;
    validate_gcp_name("zone", zone, 32)?;
    validate_safe_id("git_ref", &opts.git_ref, 64)?;
    if !opts.repo_url.starts_with("https://")
        || opts
            .repo_url
            .bytes()
            .any(|b| b.is_ascii_whitespace() || matches!(b, b'\'' | b'"' | b';' | b'$' | b'`'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Unsafe --repo-url '{}'", opts.repo_url),
        ));
    }
    let max_hours = opts.max_hours.clamp(1, 24);
    let max_mins = max_hours * 60;
    let bin_flag = if opts.upload_binary_archives {
        "--upload-binary-archives"
    } else {
        ""
    };
    let prune_flag = if opts.prune_local_epochs {
        "--prune-local-epochs"
    } else {
        ""
    };
    let auto_delete_str = if opts.auto_delete { "1" } else { "0" };

    Ok(format!(
        r#"#!/bin/bash
set -euo pipefail
exec > >(tee -a /var/log/roman-cloud-worker.log) 2>&1

BUCKET="{bucket}"
RUN_ID="{run_id}"
VM_NAME="{vm_name}"
PROJECT="{project}"
ZONE="{zone}"
REPO_URL="{repo_url}"
GIT_REF="{git_ref}"
WORKERS="{workers}"
AUTO_DELETE="{auto_delete_str}"
GCS_RUN_URI="gs://${{BUCKET}}/runs/${{RUN_ID}}"
WORK_DIR="/var/lib/roman-cloud/${{RUN_ID}}"

# Hard safety failsafe so a crashed worker can NEVER burn credits indefinitely.
shutdown -h +{max_mins} "Roman cloud worker hard {max_hours}h safety cap" || true

cleanup_and_exit() {{
  local rc=$?
  echo "=== Roman cloud worker exiting (rc=${{rc}}) at $(date -u +%Y-%m-%dT%H:%M:%SZ) ==="
  gcloud storage cp /var/log/roman-cloud-worker.log "${{GCS_RUN_URI}}/worker_console.log" || true
  if [ "${{AUTO_DELETE}}" = "1" ]; then
    echo "=== Auto-deleting VM ${{VM_NAME}} in ${{ZONE}} ==="
    gcloud compute instances delete "${{VM_NAME}}" --project="${{PROJECT}}" --zone="${{ZONE}}" --quiet || poweroff
  else
    poweroff || true
  fi
}}
trap cleanup_and_exit EXIT

mkdir -p "${{WORK_DIR}}" /opt/roman-bin
export HOME="/root"
export PATH="/root/.cargo/bin:/snap/bin:/usr/local/bin:/usr/bin:/bin"

echo "=== Bootstrapping dependencies (libturbojpeg0-dev + curl + git) ==="
apt-get update -qq
DEBIAN_FRONTEND=noninteractive apt-get install -y -qq libturbojpeg0-dev curl ca-certificates tar gzip git

RESOLVED_SHA=$(git ls-remote "${{REPO_URL}}" "${{GIT_REF}}" | awk 'NR==1{{print $1}}')
if [ -z "${{RESOLVED_SHA}}" ]; then
  RESOLVED_SHA="${{GIT_REF}}"
fi
CPU_TAG="generic"
if grep -q "avx512f" /proc/cpuinfo 2>/dev/null; then
  CPU_TAG="avx512"
elif grep -q "avx2" /proc/cpuinfo 2>/dev/null; then
  CPU_TAG="avx2"
fi
BIN_CACHE_URI="gs://${{BUCKET}}/bin/${{RESOLVED_SHA}}-linux-$(uname -m)-${{CPU_TAG}}/roman-star-analyzer"

BIN="/opt/roman-bin/roman-star-analyzer"
if gcloud storage cp "${{BIN_CACHE_URI}}" "${{BIN}}" 2>/dev/null; then
  chmod +x "${{BIN}}"
  echo "=== Reused prebuilt Linux release binary from ${{BIN_CACHE_URI}} ==="
else
  echo "=== Building native (${{CPU_TAG}}) Linux release binary once from ${{REPO_URL}} @ ${{GIT_REF}} (${{RESOLVED_SHA}}) ==="
  DEBIAN_FRONTEND=noninteractive apt-get install -y -qq build-essential pkg-config
  if ! command -v cargo >/dev/null 2>&1; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
    export PATH="/root/.cargo/bin:$PATH"
  fi
  rm -rf /opt/roman-src
  git clone --depth 1 --branch "${{GIT_REF}}" "${{REPO_URL}}" /opt/roman-src || (
    git clone "${{REPO_URL}}" /opt/roman-src && git -C /opt/roman-src checkout "${{GIT_REF}}"
  )
  cd /opt/roman-src
  RUSTFLAGS="-C target-cpu=native" cargo build --release --locked
  cp target/release/roman-star-analyzer "${{BIN}}"
  chmod +x "${{BIN}}"
  gcloud storage cp "${{BIN}}" "${{BIN_CACHE_URI}}" || true
fi

echo "=== Fetching work plan from ${{GCS_RUN_URI}}/plan.json ==="
gcloud storage cp "${{GCS_RUN_URI}}/plan.json" "${{WORK_DIR}}/plan.json"

echo "=== Launching roman-star-analyzer cloud run ==="
"${{BIN}}" cloud run \
  --plan "${{WORK_DIR}}/plan.json" \
  --work-dir "${{WORK_DIR}}" \
  --run-id "${{RUN_ID}}" \
  --workers "${{WORKERS}}" \
  --gcs-run-uri "${{GCS_RUN_URI}}" \
  --resume \
  {bin_flag} \
  {prune_flag}
"#,
        repo_url = opts.repo_url,
        git_ref = opts.git_ref,
        workers = opts.workers,
    ))
}

fn zone_to_region(zone: &str) -> String {
    let parts: Vec<&str> = zone.split('-').collect();
    if parts.len() >= 3 {
        format!("{}-{}", parts[0], parts[1])
    } else {
        "us-east4".to_string()
    }
}

/// Launches a zero-SSH GCP Compute Engine worker executing `plan_path`, uploading the plan to a
/// regional GCS bucket (`gs://<project>-roman-cloud/`) and returning live status/fetch commands.
pub fn launch_gcp_cloud_run(
    plan_path: &Path,
    opts: &GcpLaunchOptions,
) -> io::Result<GcpLaunchSummary> {
    let plan = load_cloud_work_plan(plan_path)?;
    validate_gcp_name("project", &opts.project, 63)?;
    validate_gcp_name("zone", &opts.zone, 32)?;
    validate_gcp_name("machine_type", &opts.machine_type, 48)?;

    let bucket = opts
        .bucket
        .clone()
        .unwrap_or_else(|| format!("{}-roman-cloud", opts.project));
    validate_gcp_name("bucket", &bucket, 63)?;

    let run_id = opts
        .run_id
        .clone()
        .unwrap_or_else(|| format!("{}-{}", plan.plan_id, compact_utc_stamp()));
    validate_safe_id("run_id", &run_id, 80)?;

    let vm_name = opts.vm_name.clone().unwrap_or_else(|| {
        let slug: String = plan
            .preset
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .take(24)
            .collect();
        let slug = slug.trim_matches('-');
        let stamp = compact_utc_stamp();
        let hhmmss = stamp.split('-').nth(1).unwrap_or("000000");
        format!("roman-{slug}-{hhmmss}")
    });
    validate_gcp_name("vm_name", &vm_name, 63)?;

    let gcs_run_uri = format!("gs://{bucket}/runs/{run_id}");
    let startup_script =
        render_gcp_startup_script(&bucket, &run_id, &vm_name, &opts.project, &opts.zone, opts)?;

    let summary = GcpLaunchSummary {
        run_id: run_id.clone(),
        vm_name: vm_name.clone(),
        project: opts.project.clone(),
        zone: opts.zone.clone(),
        machine_type: opts.machine_type.clone(),
        disk_gb: opts.disk_gb.max(50),
        spot: opts.spot,
        max_hours: opts.max_hours.clamp(1, 24),
        auto_delete: opts.auto_delete,
        bucket: bucket.clone(),
        gcs_run_uri: gcs_run_uri.clone(),
        plan_id: plan.plan_id.clone(),
        targets: plan.targets.len(),
        total_exposures: plan.estimate.total_exposures,
        estimate: plan.estimate.clone(),
        dry_run: opts.dry_run,
        status_command: format!(
            "roman-star-analyzer cloud gcp-status --project {} --zone {} --run-id {} --vm {}",
            opts.project, opts.zone, run_id, vm_name
        ),
        fetch_command: format!(
            "roman-star-analyzer cloud gcp-fetch --project {} --run-id {} --out out/cloud_runs/{}",
            opts.project, run_id, run_id
        ),
        destroy_command: format!(
            "roman-star-analyzer cloud gcp-destroy --project {} --zone {} --vm {}",
            opts.project, opts.zone, vm_name
        ),
    };

    if opts.dry_run {
        return Ok(summary);
    }

    // 1. Ensure regional GCS bucket exists ($0 transfer from VM in same region).
    let region = zone_to_region(&opts.zone);
    let bucket_uri = format!("gs://{bucket}");
    let ls_ok = Command::new("gcloud")
        .args([
            "storage",
            "buckets",
            "describe",
            &bucket_uri,
            "--project",
            &opts.project,
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ls_ok {
        let mk = Command::new("gcloud")
            .args([
                "storage",
                "buckets",
                "create",
                &bucket_uri,
                "--project",
                &opts.project,
                "--location",
                &region,
                "--uniform-bucket-level-access",
            ])
            .output()?;
        if !mk.status.success() {
            return Err(io::Error::other(format!(
                "Failed to create GCS bucket {bucket_uri}: {}",
                String::from_utf8_lossy(&mk.stderr).trim()
            )));
        }
    }

    // 2. Upload plan.json to GCS and write startup script to a temp file.
    gcs_cp(
        &plan_path.to_string_lossy(),
        &format!("{gcs_run_uri}/plan.json"),
        false,
    )?;
    let tmp_script = std::env::temp_dir().join(format!("roman_gcp_startup_{run_id}.sh"));
    fs::write(&tmp_script, &startup_script)?;

    let disk_type = opts.disk_type.as_str();
    if !matches!(disk_type, "pd-balanced" | "pd-standard" | "pd-ssd") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Unsupported disk_type '{disk_type}' (allowed: pd-balanced, pd-standard, pd-ssd)"
            ),
        ));
    }

    // 3. Create VM instance with compute-rw + storage-rw scopes (needed for self-delete + GCS).
    let mut args = vec![
        "compute".to_string(),
        "instances".to_string(),
        "create".to_string(),
        vm_name.clone(),
        format!("--project={}", opts.project),
        format!("--zone={}", opts.zone),
        format!("--machine-type={}", opts.machine_type),
        "--image-family=ubuntu-2404-lts-amd64".to_string(),
        "--image-project=ubuntu-os-cloud".to_string(),
        format!("--boot-disk-size={}GB", opts.disk_gb.max(50)),
        format!("--boot-disk-type={disk_type}"),
        "--scopes=storage-rw,compute-rw".to_string(),
        format!(
            "--metadata-from-file=startup-script={}",
            tmp_script.display()
        ),
    ];
    if opts.spot {
        args.push("--provisioning-model=SPOT".to_string());
        args.push("--instance-termination-action=DELETE".to_string());
    }

    let out = Command::new("gcloud").args(&args).output()?;
    let _ = fs::remove_file(&tmp_script);
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "Failed to create GCP VM '{vm_name}': {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }

    Ok(summary)
}

/// Checks live GCS `progress.json` + VM state without SSH.
pub fn check_gcp_cloud_status(
    project: &str,
    zone: &str,
    run_id: &str,
    vm_name: Option<&str>,
    bucket: Option<&str>,
) -> io::Result<serde_json::Value> {
    validate_gcp_name("project", project, 63)?;
    validate_gcp_name("zone", zone, 32)?;
    validate_safe_id("run_id", run_id, 80)?;
    let bucket_name = bucket
        .map(str::to_string)
        .unwrap_or_else(|| format!("{project}-roman-cloud"));
    validate_gcp_name("bucket", &bucket_name, 63)?;

    let vm_status = if let Some(vm) = vm_name {
        validate_gcp_name("vm_name", vm, 63)?;
        let out = Command::new("gcloud")
            .args([
                "compute",
                "instances",
                "describe",
                vm,
                "--project",
                project,
                "--zone",
                zone,
                "--format=value(status)",
            ])
            .output()?;
        if out.status.success() {
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        } else {
            "NOT_FOUND_OR_DELETED".to_string()
        }
    } else {
        "UNSPECIFIED".to_string()
    };

    let progress_uri = format!("gs://{bucket_name}/runs/{run_id}/progress.json");
    let cat = Command::new("gcloud")
        .args(["storage", "cat", &progress_uri])
        .output()?;
    let progress_json: serde_json::Value = if cat.status.success() {
        serde_json::from_slice(&cat.stdout).unwrap_or(serde_json::Value::Null)
    } else {
        serde_json::Value::Null
    };

    Ok(serde_json::json!({
        "runId": run_id,
        "project": project,
        "zone": zone,
        "vmName": vm_name,
        "vmStatus": vm_status,
        "gcsRunUri": format!("gs://{bucket_name}/runs/{run_id}"),
        "progress": progress_json,
    }))
}

/// Fetches exported thin shards, cross-visit links, and run report from GCS to `out_dir`.
pub fn fetch_gcp_cloud_run(
    project: &str,
    run_id: &str,
    out_dir: &Path,
    bucket: Option<&str>,
    include_archives: bool,
) -> io::Result<PathBuf> {
    validate_gcp_name("project", project, 63)?;
    validate_safe_id("run_id", run_id, 80)?;
    let bucket_name = bucket
        .map(str::to_string)
        .unwrap_or_else(|| format!("{project}-roman-cloud"));
    validate_gcp_name("bucket", &bucket_name, 63)?;
    fs::create_dir_all(out_dir)?;

    let base = format!("gs://{bucket_name}/runs/{run_id}");
    for file in [
        "plan.json",
        "progress.json",
        "cloud_run_report.json",
        "worker_console.log",
    ] {
        let _ = gcs_cp(
            &format!("{base}/{file}"),
            &out_dir.join(file).to_string_lossy(),
            false,
        );
    }
    for subdir in ["exports", "visit_links", "logs"] {
        let _ = gcs_cp(
            &format!("{base}/{subdir}"),
            &out_dir.to_string_lossy(),
            true,
        );
    }
    if include_archives {
        let _ = gcs_cp(
            &format!("{base}/archives"),
            &out_dir.to_string_lossy(),
            true,
        );
    }
    Ok(out_dir.to_path_buf())
}

/// Immediately deletes a GCP worker VM to guarantee zero ongoing compute charges.
pub fn destroy_gcp_cloud_vm(project: &str, zone: &str, vm_name: &str) -> io::Result<()> {
    validate_gcp_name("project", project, 63)?;
    validate_gcp_name("zone", zone, 32)?;
    validate_gcp_name("vm_name", vm_name, 63)?;
    let out = Command::new("gcloud")
        .args([
            "compute",
            "instances",
            "delete",
            vm_name,
            "--project",
            project,
            "--zone",
            zone,
            "--quiet",
        ])
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "Failed to delete GCP VM '{vm_name}': {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(())
}
