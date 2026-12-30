//! Citizen-science survey sector discovery and resumable multi-sector batch workflow.
//!
//! Eliminates manual STScI S3 URL hunting and shell glue by providing:
//! - `list_survey_sectors`: lists canonical Roman public survey sectors and compares against
//!   `inventory/community_inventory.json` to identify open/unscanned targets.
//! - `plan_contributor_batch`: selects open sectors, resolves real STScI S3 L2 `.asdf` exposure
//!   URLs, and writes a resumable `batch_plan.json`.
//! - `run_contributor_batch`: executes canonical `RCE3` ingestion with per-sector checkpoints
//!   (`--resume`) and automatic scratch cleanup.
//! - `export_contributor_batch`: sanitizes and exports completed sectors into
//!   `contributions/<sector>/<handle>/` and runs offline zero-trust batch policy verification.

use crate::archive::{ApertureChoice, RomanArchive, CANONICAL_MAX_STARS};
use crate::share::{
    export_contribution_shard_with_options, is_valid_handle, verify_contribution_batch,
    BatchPolicy, CommunityInventory, ContributionBatchReport, DEFAULT_MIN_EPOCHS_PER_SECTOR,
    OFFICIAL_STSCI_PREFIX,
};
use crate::timeseries::{cleanup_archive_scratch, ingest_l2_series, IngestConfig, ReanalyzeConfig};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Definition of one canonical Roman public survey sector.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurveySectorSpec {
    pub sector_id: String,
    pub program_id: String,
    pub region_id: String,
    pub region_name: String,
    pub detector: String,
    pub filter: String,
    pub tile_gx: u32,
    pub tile_gy: u32,
    pub s3_prefix: String,
}

/// Status of a survey sector cross-referenced against `inventory/community_inventory.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurveySectorStatus {
    pub sector_id: String,
    pub program_id: String,
    pub region_id: String,
    pub region_name: String,
    pub detector: String,
    pub filter: String,
    pub tile_gx: u32,
    pub tile_gy: u32,
    pub status: String,
    pub verified_epochs: usize,
    pub contributors: Vec<String>,
    pub trust_tier: Option<String>,
}

/// Summary report returned by `sectors`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SectorsListReport {
    pub inventory_path: String,
    pub total_sectors: usize,
    pub verified_sectors: usize,
    pub open_sectors: usize,
    pub recommended_min_batch: usize,
    pub sectors: Vec<SurveySectorStatus>,
}

/// One sector task inside a resumable `BatchPlan`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchSectorTask {
    pub sector_id: String,
    pub program_id: String,
    pub region_id: String,
    pub detector: String,
    pub filter: String,
    pub tile_gx: u32,
    pub tile_gy: u32,
    pub urls: Vec<String>,
    pub status: String,
    #[serde(default)]
    pub epochs_ingested: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// Resumable contributor batch plan JSON (`batch_plan.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchPlan {
    pub schema_version: u32,
    pub work_dir: String,
    pub epochs_per_sector: usize,
    pub open_sectors_at_plan_time: usize,
    pub tasks: Vec<BatchSectorTask>,
}

/// Summary returned by `batch run`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchRunReport {
    pub plan_path: String,
    pub completed: usize,
    pub skipped_already_done: usize,
    pub failed: usize,
    pub scratch_bytes_freed: u64,
}

/// Summary returned by `batch export`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchExportReport {
    pub contributor: String,
    pub out_root: String,
    pub exported_shards: Vec<String>,
    pub offline_policy_report: ContributionBatchReport,
}

/// Returns the deterministic catalog of canonical Roman Open Universe public survey sectors:
/// - Program 1054: Galactic Bulge Time Domain Survey (`gbtds_f1_wfi01`..`wfi18`)
/// - Program 1018: Large Magellanic Cloud (`lmc_f1_wfi01`..`wfi18`)
pub fn canonical_survey_sectors(program_filter: Option<&str>) -> Vec<SurveySectorSpec> {
    let mut specs = Vec::with_capacity(36);
    for det_num in 1..=18u32 {
        let det = format!("wfi{det_num:02}");
        if program_filter.is_none() || program_filter == Some("1054") {
            specs.push(SurveySectorSpec {
                sector_id: format!("gbtds_f1_{det}"),
                program_id: "1054".to_string(),
                region_id: "milky-way-heart".to_string(),
                region_name: "The heart of the Milky Way".to_string(),
                detector: det.to_ascii_uppercase(),
                filter: "F146".to_string(),
                tile_gx: 10,
                tile_gy: 17,
                // Group 02 stared Galactic Bulge time-series field (NOT Group 01 wide mosaic slews!)
                s3_prefix: "roman/public/1054/L2/r0105402002001".to_string(),
            });
        }
        if program_filter.is_none() || program_filter == Some("1018") {
            specs.push(SurveySectorSpec {
                sector_id: format!("lmc_1018_{det}"),
                program_id: "1018".to_string(),
                region_id: "lmc".to_string(),
                region_name: "Large Magellanic Cloud".to_string(),
                detector: det.to_ascii_uppercase(),
                filter: "F146".to_string(),
                tile_gx: 15,
                tile_gy: 16,
                // Group 02 stared 21h LMC time-series field (NOT Group 01 mosaic slews!)
                s3_prefix: "roman/public/1018/L2/r0101802001001".to_string(),
            });
        }
    }
    specs
}

/// Resolves the active community inventory path when the user did not specify `--inventory`
/// explicitly: automatically prefers the gitignored `out/community_inventory_cache.json`
/// written by `sync-inventory` whenever it is newer than the committed `inventory/community_inventory.json`.
pub fn resolve_default_inventory_path() -> PathBuf {
    let committed = PathBuf::from("inventory/community_inventory.json");
    let cached = PathBuf::from("out/community_inventory_cache.json");
    if !cached.exists() {
        return committed;
    }
    if !committed.exists() {
        return cached;
    }
    let read_ts = |p: &Path| -> String {
        fs::read(p)
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|v| v.get("updatedAt")?.as_str().map(|s| s.to_string()))
            .unwrap_or_default()
    };
    let ts_cached = read_ts(&cached);
    let ts_committed = read_ts(&committed);
    if !ts_cached.is_empty() && !ts_committed.is_empty() {
        return if ts_cached >= ts_committed {
            cached
        } else {
            committed
        };
    }
    if !ts_cached.is_empty() {
        return cached;
    }
    if !ts_committed.is_empty() {
        return committed;
    }
    let m_cached = fs::metadata(&cached).and_then(|m| m.modified()).ok();
    let m_committed = fs::metadata(&committed).and_then(|m| m.modified()).ok();
    if m_cached >= m_committed {
        cached
    } else {
        committed
    }
}

/// Returns true ONLY if `s3_key` belongs to the exact stared multi-epoch pointing for `spec`
/// (filtering out Group 01 mosaic slews AND non-Field-1 sub-pointings in Program 1054!).
pub fn matches_sector_pointing(spec: &SurveySectorSpec, s3_key: &str) -> bool {
    if !s3_key.starts_with(&spec.s3_prefix) {
        return false;
    }
    let low = s3_key.to_ascii_lowercase();
    let det_pat = format!("_{}_", spec.detector.to_ascii_lowercase());
    let filt_pat = format!("_{}_", spec.filter.to_ascii_lowercase());
    if !(low.contains(&det_pat) && low.contains(&filt_pat) && low.ends_with("_cal.asdf")) {
        return false;
    }
    if spec.program_id == "1054" {
        // Program 1054 Group 02 contains 6 distinct Galactic Bulge fields interleaved in 6-visit
        // cycles; Field 1 (`gbtds_f1_*`) uses visits 001, 007, 013, 019, 025 in passes 002 & 003
        // (all within ~0.40" of the exact same sky pointing).
        let fname = s3_key.rsplit('/').next().unwrap_or("");
        let stem = fname.split('_').next().unwrap_or("");
        if stem.len() != 20 || !stem.starts_with("r0105402002001") {
            return false;
        }
        let pass = &stem[14..17];
        let visit = &stem[17..20];
        let valid_pass = matches!(pass, "002" | "003");
        let valid_visit = matches!(visit, "001" | "007" | "013" | "019" | "025");
        return valid_pass && valid_visit;
    }
    true
}

/// Lists canonical survey sectors and cross-references against `inventory_path` to identify
/// which sectors are already verified vs. still open for community scanning.
pub fn list_survey_sectors(
    inventory_path: &Path,
    only_open: bool,
    program_filter: Option<&str>,
) -> io::Result<SectorsListReport> {
    let inv: Option<CommunityInventory> = if inventory_path.exists() {
        let bytes = fs::read(inventory_path)?;
        let parsed: CommunityInventory = serde_json::from_slice(&bytes).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "Malformed community inventory '{}': {e}",
                    inventory_path.display()
                ),
            )
        })?;
        Some(parsed)
    } else {
        None
    };

    let mut verified_by_id = BTreeMap::new();
    let mut verified_by_region_det = BTreeMap::new();
    if let Some(i) = inv {
        for s in i.sectors {
            if let Some(ref det) = s.detector {
                verified_by_region_det
                    .insert((s.region_id.clone(), det.to_ascii_uppercase()), s.clone());
            }
            verified_by_id.insert(s.sector_id.clone(), s);
        }
    }

    let all_specs = canonical_survey_sectors(program_filter);
    let mut rows = Vec::with_capacity(all_specs.len());
    let mut verified_count = 0usize;
    let mut open_count = 0usize;

    for spec in all_specs {
        let matched = verified_by_id.get(&spec.sector_id).or_else(|| {
            verified_by_region_det.get(&(spec.region_id.clone(), spec.detector.clone()))
        });
        if let Some(sec) = matched {
            verified_count += 1;
            if !only_open {
                rows.push(SurveySectorStatus {
                    sector_id: spec.sector_id,
                    program_id: spec.program_id,
                    region_id: spec.region_id,
                    region_name: spec.region_name,
                    detector: spec.detector,
                    filter: spec.filter,
                    tile_gx: spec.tile_gx,
                    tile_gy: spec.tile_gy,
                    status: "verified".to_string(),
                    verified_epochs: sec.epochs_count,
                    contributors: sec.contributors.clone(),
                    trust_tier: Some(sec.trust_tier.clone()),
                });
            }
        } else {
            open_count += 1;
            rows.push(SurveySectorStatus {
                sector_id: spec.sector_id,
                program_id: spec.program_id,
                region_id: spec.region_id,
                region_name: spec.region_name,
                detector: spec.detector,
                filter: spec.filter,
                tile_gx: spec.tile_gx,
                tile_gy: spec.tile_gy,
                status: "open".to_string(),
                verified_epochs: 0,
                contributors: Vec::new(),
                trust_tier: None,
            });
        }
    }

    // Always compute `recommended_min_batch` from the GLOBAL unfiltered open sector count
    // so program-filtered views match CI's global PR batch policy!
    let global_open_count = if program_filter.is_some() {
        canonical_survey_sectors(None)
            .into_iter()
            .filter(|spec| {
                !verified_by_id.contains_key(&spec.sector_id)
                    && !verified_by_region_det
                        .contains_key(&(spec.region_id.clone(), spec.detector.clone()))
            })
            .count()
    } else {
        open_count
    };

    let policy = BatchPolicy {
        open_sectors: Some(global_open_count),
        ..Default::default()
    };

    Ok(SectorsListReport {
        inventory_path: inventory_path.display().to_string(),
        total_sectors: verified_count + open_count,
        verified_sectors: verified_count,
        open_sectors: open_count,
        recommended_min_batch: policy.required_min_sectors(),
        sectors: rows,
    })
}

/// Lists `.asdf` object keys for a given Roman S3 prefix (`roman/public/<prog>/L2/`) via S3 XML API.
pub fn fetch_stsci_s3_keys(s3_prefix: &str, max_pages: usize) -> io::Result<Vec<String>> {
    let mut keys = Vec::new();
    let mut token: Option<String> = None;
    for _ in 0..max_pages.max(1) {
        let mut url = format!(
            "https://stpubdata.s3.amazonaws.com/?list-type=2&prefix={s3_prefix}&max-keys=1000"
        );
        if let Some(ref t) = token {
            let enc = t
                .replace('%', "%25")
                .replace('+', "%2B")
                .replace('/', "%2F")
                .replace('=', "%3D");
            url.push_str("&continuation-token=");
            url.push_str(&enc);
        }
        let out = Command::new("curl")
            .args(["-fsSL", "--max-time", "20", &url])
            .output()?;
        if !out.status.success() {
            return Err(io::Error::other(format!(
                "Failed to list STScI S3 prefix '{s3_prefix}': {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        let xml = String::from_utf8_lossy(&out.stdout);
        let mut rest = xml.as_ref();
        while let Some(s) = rest.find("<Key>") {
            let after = &rest[s + 5..];
            if let Some(e) = after.find("</Key>") {
                let k = &after[..e];
                if k.ends_with(".asdf") {
                    keys.push(k.to_string());
                }
                rest = &after[e + 6..];
            } else {
                break;
            }
        }
        token = xml
            .find("<NextContinuationToken>")
            .and_then(|s| {
                let after = &xml[s + 23..];
                after.find("</NextContinuationToken>").map(|e| {
                    after[..e]
                        .replace("&amp;", "&")
                        .replace("&lt;", "<")
                        .replace("&gt;", ">")
                })
            })
            .filter(|t| !t.is_empty());
        if token.is_none() {
            break;
        }
    }
    keys.sort();
    keys.dedup();
    Ok(keys)
}

/// Selects up to `limit` evenly spaced URLs from a sorted slice to maximize temporal baseline.
pub fn select_spaced_urls(keys: &[String], limit: usize) -> Vec<String> {
    if keys.is_empty() || limit == 0 {
        return Vec::new();
    }
    if keys.len() <= limit {
        return keys
            .iter()
            .map(|k| format!("https://stpubdata.s3.amazonaws.com/{k}"))
            .collect();
    }
    let mut selected = Vec::with_capacity(limit);
    let mut used = BTreeSet::new();
    for i in 0..limit {
        let idx = if limit == 1 {
            0
        } else {
            (i * (keys.len() - 1)) / (limit - 1)
        };
        if used.insert(idx) {
            selected.push(format!("https://stpubdata.s3.amazonaws.com/{}", keys[idx]));
        }
    }
    selected
}

/// Plans a resumable multi-sector contributor batch from open survey sectors.
pub fn plan_contributor_batch(
    inventory_path: &Path,
    out_plan_path: &Path,
    work_dir: &Path,
    count: usize,
    epochs_per_sector: usize,
    program_filter: Option<&str>,
    preloaded_keys: Option<&BTreeMap<String, Vec<String>>>,
) -> io::Result<BatchPlan> {
    let report = list_survey_sectors(inventory_path, true, program_filter)?;
    let global_open_sectors = if program_filter.is_some() {
        list_survey_sectors(inventory_path, true, None)?.open_sectors
    } else {
        report.open_sectors
    };
    let target_epochs = epochs_per_sector.max(DEFAULT_MIN_EPOCHS_PER_SECTOR);
    let target_count = count.max(1);

    let specs_by_id: BTreeMap<String, SurveySectorSpec> = canonical_survey_sectors(program_filter)
        .into_iter()
        .map(|s| (s.sector_id.clone(), s))
        .collect();

    let mut keys_cache: BTreeMap<String, Vec<String>> = preloaded_keys.cloned().unwrap_or_default();
    let mut tasks = Vec::new();

    for open in report.sectors {
        if tasks.len() >= target_count {
            break;
        }
        let Some(spec) = specs_by_id.get(&open.sector_id) else {
            continue;
        };
        if !keys_cache.contains_key(&spec.s3_prefix) {
            // Paginate until S3 exhaustion (20 pages for 1054, 47 pages for 1018) so full
            // temporal baselines (e.g., all 648 LMC exposures across 21.2h) are never truncated!
            let fetched = fetch_stsci_s3_keys(&spec.s3_prefix, 100)?;
            keys_cache.insert(spec.s3_prefix.clone(), fetched);
        }
        let matching: Vec<String> = keys_cache
            .get(&spec.s3_prefix)
            .into_iter()
            .flatten()
            .filter(|k| matches_sector_pointing(spec, k))
            .cloned()
            .collect();
        if matching.len() < DEFAULT_MIN_EPOCHS_PER_SECTOR {
            continue;
        }
        let urls = select_spaced_urls(&matching, target_epochs);
        if urls.iter().all(|u| u.starts_with(OFFICIAL_STSCI_PREFIX)) {
            tasks.push(BatchSectorTask {
                sector_id: spec.sector_id.clone(),
                program_id: spec.program_id.clone(),
                region_id: spec.region_id.clone(),
                detector: spec.detector.clone(),
                filter: spec.filter.clone(),
                tile_gx: spec.tile_gx,
                tile_gy: spec.tile_gy,
                urls,
                status: "pending".to_string(),
                epochs_ingested: 0,
                last_error: None,
            });
        }
    }

    if tasks.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "No open survey sectors with >= 6 public STScI L2 exposures were found",
        ));
    }

    let plan = BatchPlan {
        schema_version: 1,
        work_dir: work_dir.display().to_string(),
        epochs_per_sector: target_epochs,
        open_sectors_at_plan_time: global_open_sectors,
        tasks,
    };

    if let Some(parent) = out_plan_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(
        out_plan_path,
        serde_json::to_vec_pretty(&plan).map_err(io::Error::other)?,
    )?;
    Ok(plan)
}

/// Executes a planned contributor batch with per-sector checkpointing (`--resume`) and automatic
/// scratch cleanup after every sector.
pub fn run_contributor_batch(plan_path: &Path, resume: bool) -> io::Result<BatchRunReport> {
    let mut plan: BatchPlan = serde_json::from_slice(&fs::read(plan_path)?).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Invalid batch plan: {e}"),
        )
    })?;

    let work_root = PathBuf::from(&plan.work_dir);
    fs::create_dir_all(&work_root)?;

    let mut completed = 0usize;
    let mut skipped_already_done = 0usize;
    let mut failed = 0usize;
    let mut scratch_bytes_freed = 0u64;

    let total_tasks = plan.tasks.len();
    for idx in 0..total_tasks {
        let sector_id = plan.tasks[idx].sector_id.clone();
        let urls = plan.tasks[idx].urls.clone();
        let arc_dir = work_root.join(&sector_id);
        let planned_obs_ids: BTreeSet<String> = urls
            .iter()
            .map(|u| {
                u.rsplit('/')
                    .next()
                    .unwrap_or(u)
                    .trim_end_matches(".asdf")
                    .to_string()
            })
            .collect();
        let existing_matches_plan = |dir: &Path| -> bool {
            RomanArchive::open_existing(dir)
                .and_then(|a| {
                    let m = a.load_manifest()?;
                    let master_ok =
                        !m.master_obs_id.is_empty() && planned_obs_ids.contains(&m.master_obs_id);
                    let all_in_plan = !m.epochs.is_empty()
                        && m.epochs.iter().all(|e| planned_obs_ids.contains(&e.obs_id));
                    Ok(master_ok && all_in_plan)
                })
                .unwrap_or(false)
        };
        if resume && plan.tasks[idx].status == "completed" {
            let valid_on_disk = existing_matches_plan(&arc_dir)
                && RomanArchive::open_existing(&arc_dir)
                    .and_then(|a| {
                        let v = a.validate()?;
                        let m = a.load_manifest()?;
                        let aligned = m.epochs.iter().filter(|e| e.alignment_accepted).count();
                        Ok(v.valid && aligned >= DEFAULT_MIN_EPOCHS_PER_SECTOR)
                    })
                    .unwrap_or(false);
            if valid_on_disk {
                skipped_already_done += 1;
                continue;
            }
            eprintln!(
                "[batch {}/{}] Sector {} was marked completed but archive '{}' is missing, mismatched, or has < {} aligned epochs; re-running",
                idx + 1,
                total_tasks,
                sector_id,
                arc_dir.display(),
                DEFAULT_MIN_EPOCHS_PER_SECTOR
            );
            plan.tasks[idx].status = "pending".to_string();
        }
        // If a stale or mismatched local work archive already exists (e.g., from an earlier
        // wrong pointing or different plan), reset it cleanly before ingesting the new plan!
        if arc_dir.join("manifest.json").exists() && !existing_matches_plan(&arc_dir) {
            eprintln!(
                "[batch {}/{}] Existing work archive '{}' does not match current plan URLs; resetting clean work directory",
                idx + 1,
                total_tasks,
                arc_dir.display()
            );
            let _ = fs::remove_dir_all(&arc_dir);
        }
        eprintln!(
            "[batch {}/{}] Scanning sector {} ({} exposures) -> {}",
            idx + 1,
            total_tasks,
            sector_id,
            urls.len(),
            arc_dir.display()
        );
        let cfg = IngestConfig {
            canonical_catalog: None,
            max_stars: CANONICAL_MAX_STARS,
            store_stamps: false,
            keep_raw: false,
            run_analysis: true,
            reanalyze: ReanalyzeConfig {
                aperture: ApertureChoice::R25,
                ..Default::default()
            },
        };
        match ingest_l2_series(&urls, &arc_dir, &cfg) {
            Ok((_sum, _pkts, newly, skipped)) => {
                let (accepted_epochs, total_epochs) = RomanArchive::open_existing(&arc_dir)
                    .and_then(|a| a.load_manifest())
                    .map(|m| {
                        let acc = m.epochs.iter().filter(|e| e.alignment_accepted).count();
                        (acc, m.epochs.len())
                    })
                    .unwrap_or((0, newly + skipped));
                plan.tasks[idx].epochs_ingested = accepted_epochs;
                if accepted_epochs < DEFAULT_MIN_EPOCHS_PER_SECTOR {
                    let msg = format!(
                        "Only {accepted_epochs} of {total_epochs} exposure(s) passed astrometric alignment (minimum required: {DEFAULT_MIN_EPOCHS_PER_SECTOR})"
                    );
                    eprintln!(
                        "[batch {}/{}] FAILED {}: {}",
                        idx + 1,
                        total_tasks,
                        sector_id,
                        msg
                    );
                    plan.tasks[idx].status = "failed".to_string();
                    plan.tasks[idx].last_error = Some(msg);
                    failed += 1;
                } else {
                    plan.tasks[idx].status = "completed".to_string();
                    plan.tasks[idx].last_error = None;
                    completed += 1;
                }
            }
            Err(e) => {
                plan.tasks[idx].status = "failed".to_string();
                plan.tasks[idx].last_error = Some(e.to_string());
                failed += 1;
            }
        }
        scratch_bytes_freed += cleanup_archive_scratch(&arc_dir).unwrap_or(0);
        // Save checkpoint immediately so interruption never loses completed sectors!
        fs::write(
            plan_path,
            serde_json::to_vec_pretty(&plan).map_err(io::Error::other)?,
        )?;
    }

    Ok(BatchRunReport {
        plan_path: plan_path.display().to_string(),
        completed,
        skipped_already_done,
        failed,
        scratch_bytes_freed,
    })
}

/// Exports all completed sectors from a `BatchPlan` into `<out_root>/<sector>/<contributor>/`
/// atomically: stages the full batch first, validates zero-trust batch policy on the staged
/// shards, and publishes into `out_root` ONLY if the entire batch passes policy (preventing
/// failed exports from leaving partial directories behind!).
pub fn export_contributor_batch(
    plan_path: &Path,
    contributor: &str,
    out_root: &Path,
    force: bool,
) -> io::Result<BatchExportReport> {
    if !is_valid_handle(contributor) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Invalid contributor handle '{contributor}'"),
        ));
    }
    let plan: BatchPlan = serde_json::from_slice(&fs::read(plan_path)?).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Invalid batch plan: {e}"),
        )
    })?;

    let work_root = PathBuf::from(&plan.work_dir);
    let completed_tasks: Vec<&BatchSectorTask> = plan
        .tasks
        .iter()
        .filter(|t| t.status == "completed")
        .collect();
    if completed_tasks.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "No completed sectors in batch plan to export (run `batch run --plan ...` first)",
        ));
    }

    fs::create_dir_all(out_root)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let stage_root = out_root.join(format!(
        ".batch_export_stage_{}_{}",
        std::process::id(),
        nanos
    ));
    let _ = fs::remove_dir_all(&stage_root);
    fs::create_dir_all(&stage_root)?;
    struct BatchStageGuard(PathBuf);
    impl Drop for BatchStageGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _stage_guard = BatchStageGuard(stage_root.clone());

    let mut staged_paths = Vec::with_capacity(completed_tasks.len());
    for task in &completed_tasks {
        let src_dir = work_root.join(&task.sector_id);
        let stage_dst = stage_root.join(&task.sector_id).join(contributor);
        export_contribution_shard_with_options(
            &src_dir,
            &stage_dst,
            contributor,
            &task.sector_id,
            &task.region_id,
            Some(task.tile_gx),
            Some(task.tile_gy),
            true,
        )?;
        staged_paths.push(stage_dst);
    }

    let policy = BatchPolicy {
        open_sectors: Some(plan.open_sectors_at_plan_time),
        ..Default::default()
    };
    let offline_policy_report = verify_contribution_batch(&staged_paths, 0, &policy)?;

    if !offline_policy_report.passed {
        // Leave `out_root` completely untouched when batch policy fails!
        return Ok(BatchExportReport {
            contributor: contributor.to_string(),
            out_root: out_root.display().to_string(),
            exported_shards: Vec::new(),
            offline_policy_report,
        });
    }

    // Preflight EVERY destination BEFORE modifying a single directory in `out_root` so a
    // destination collision on sector #2 can NEVER leave sector #1 partially published!
    for task in &completed_tasks {
        let src_dir = work_root.join(&task.sector_id);
        let dst_dir = out_root.join(&task.sector_id).join(contributor);
        crate::share::preflight_export_destination(&src_dir, &dst_dir, force)?;
    }

    // Batch policy & destination preflight passed! Move staged shards into
    // `out_root/<sector>/<contributor>/` with transactional rollback on any mid-batch I/O error.
    let mut final_paths = Vec::with_capacity(completed_tasks.len());
    let mut published: Vec<(PathBuf, Option<PathBuf>, Option<PathBuf>)> =
        Vec::with_capacity(completed_tasks.len());
    for (idx, (task, stage_dst)) in completed_tasks.iter().zip(staged_paths.iter()).enumerate() {
        let sector_parent = out_root.join(&task.sector_id);
        let created_parent = if !sector_parent.exists() {
            Some(sector_parent.clone())
        } else {
            None
        };
        let dst_dir = sector_parent.join(contributor);
        let backup_dir = if dst_dir.exists() {
            Some(stage_root.join(format!(".backup_{idx}")))
        } else {
            None
        };

        let publish_res: io::Result<()> = (|| {
            fs::create_dir_all(&sector_parent)?;
            if let Some(ref bkp) = backup_dir {
                fs::rename(&dst_dir, bkp)?;
            }
            if let Err(e) = fs::rename(stage_dst, &dst_dir) {
                if let Some(ref bkp) = backup_dir {
                    let _ = fs::rename(bkp, &dst_dir);
                }
                return Err(e);
            }
            Ok(())
        })();

        if let Err(err) = publish_res {
            for (pub_dst, pub_bkp, pub_parent) in published.into_iter().rev() {
                let _ = fs::remove_dir_all(&pub_dst);
                if let Some(bkp) = pub_bkp {
                    let _ = fs::rename(&bkp, &pub_dst);
                } else if let Some(parent) = pub_parent {
                    let _ = fs::remove_dir(&parent);
                }
            }
            if let Some(parent) = created_parent {
                let _ = fs::remove_dir(&parent);
            }
            return Err(err);
        }

        published.push((dst_dir.clone(), backup_dir, created_parent));
        final_paths.push(dst_dir);
    }

    Ok(BatchExportReport {
        contributor: contributor.to_string(),
        out_root: out_root.display().to_string(),
        exported_shards: final_paths
            .iter()
            .map(|p| p.display().to_string())
            .collect(),
        offline_policy_report,
    })
}
