//! Zero-trust opt-in progress sharing & automatic community inventory synchronization.
//!
//! Security & scientific-integrity guarantees:
//! 1. **Strict NASA/STScI origin allowlist**: Every shared epoch MUST reference an official
//!    `https://stpubdata.s3.amazonaws.com/roman/public/...asdf` exposure (blocks SSRF & forged local files).
//! 2. **Strict privacy sanitization**: Exported shards strip hostnames, local directories, usernames,
//!    and raw `.asdf` files; contributor handles are restricted to `^[A-Za-z0-9_-]{1,24}$`.
//! 3. **Bounded bundle sizes**: Rejects shards exceeding `25 MiB` total or `5 MiB` per epoch file
//!    to prevent PR/zip-bomb abuse.
//! 4. **Anti-fake-planet CI verification**: Standard shards undergo cryptographic digest validation
//!    plus random STScI S3 deterministic replay; any shard claiming a planet candidate or confirmed
//!    planet triggers **100% full-epoch S3 replay** plus independent offline reanalysis.

use crate::archive::{
    ApertureChoice, ExtractionProfile, RomanArchive, DETECTION_ALGORITHM_VERSION,
};
use crate::registry::CandidateRegistry;
use crate::timeseries::{
    cleanup_archive_scratch, reanalyze_archive, verify_archive_with_replay, ProofPacket,
    ReanalyzeConfig,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Official immutable NASA/STScI public Roman S3 prefix allowed in community shards.
pub const OFFICIAL_STSCI_PREFIX: &str = "https://stpubdata.s3.amazonaws.com/roman/public/";

/// Default GitHub raw URL for automatic community inventory synchronization.
pub const DEFAULT_COMMUNITY_INVENTORY_URL: &str =
    "https://raw.githubusercontent.com/kkollsga/roman-star-analyzer/main/inventory/community_inventory.json";

/// Maximum total byte size of a single contributed sector shard (128 MiB — accommodates uncapped
/// multi-hundred-discovery thin shards and full-depth LMC/Bulge contributions).
pub const MAX_CONTRIBUTION_TOTAL_BYTES: u64 = 128 * 1024 * 1024;
/// Maximum byte size of any individual file in a contributed shard (25 MiB).
pub const MAX_CONTRIBUTION_FILE_BYTES: u64 = 25 * 1024 * 1024;
/// Default minimum number of distinct sectors required per batched contribution PR.
pub const DEFAULT_MIN_BATCH_SECTORS: usize = 5;
/// Default minimum fraction of currently open/unscanned sectors (whichever is smaller than `min_sectors`).
pub const DEFAULT_MIN_OPEN_FRACTION: f64 = 0.10;
/// Default minimum number of aligned Roman exposures required per contributed sector.
pub const DEFAULT_MIN_EPOCHS_PER_SECTOR: usize = 6;

/// Strictly validates a contributor display handle (`1..=24` ASCII `[A-Za-z0-9_-]`).
pub fn is_valid_handle(handle: &str) -> bool {
    let len = handle.len();
    (1..=24).contains(&len)
        && handle
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Strictly validates that a `sourceUri` points to an official immutable NASA/STScI Roman `.asdf` file.
pub fn is_official_stsci_uri(uri: &str) -> bool {
    uri.starts_with(OFFICIAL_STSCI_PREFIX)
        && uri.ends_with(".asdf")
        && !uri.contains("..")
        && !uri.contains('?')
        && !uri.contains('#')
        && !uri.contains('\\')
        && !uri.bytes().any(|b| b.is_ascii_whitespace() || b < 0x20)
}

/// Sanitized metadata file written alongside an exported community contribution shard (`contribution.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContributionMetadata {
    pub schema_version: u32,
    pub sector_id: String,
    pub region_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tile_gx: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tile_gy: Option<u32>,
    pub contributor: String,
    pub exported_date_utc: String,
    pub profile_version: String,
    pub profile_digest: String,
    pub catalog_digest: String,
    pub snapshot_digest: String,
    pub filter: Option<String>,
    pub detector: Option<String>,
    pub epochs_count: usize,
    pub master_stars_count: usize,
    pub time_span_hours: f64,
    pub claims_planet_candidate: bool,
    pub total_bytes: u64,
}

/// Snapshot-bound verification receipt emitted only after live STScI S3 deterministic replay passes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationReceipt {
    pub schema_version: u32,
    pub sector_id: String,
    pub contributor: String,
    pub profile_digest: String,
    pub catalog_digest: String,
    pub snapshot_digest: String,
    pub trust_tier: String,
    pub epochs_replayed: usize,
    pub all_exact_payload_match: bool,
    pub replay_passed: bool,
    pub verified_at: String,
}

/// Report returned by `verify-contribution` (used in GitHub Actions CI and locally).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContributionVerifyReport {
    pub shard_dir: String,
    pub contributor: String,
    pub sector_id: String,
    pub passed: bool,
    pub trust_tier: String,
    pub origin_allowlist_ok: bool,
    pub profile_match_ok: bool,
    pub size_limits_ok: bool,
    pub structural_valid: bool,
    pub full_replay_required: bool,
    pub epochs_replayed: usize,
    pub replay_passed: bool,
    pub verified_planet_candidates: usize,
    pub verified_known_variables: usize,
    pub total_bytes: u64,
    pub errors: Vec<String>,
}

/// Minimum commit / batch size and trust-boundary policy enforced on community PRs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchPolicy {
    /// Minimum distinct sectors required when ample open sectors remain (default: 5).
    pub min_sectors: usize,
    /// Minimum fraction of remaining open sectors (e.g. `0.10` = 10%); effective requirement is
    /// `min(min_sectors, ceil(open_sectors * min_open_fraction))` so final survey tiles never deadlock.
    pub min_open_fraction: f64,
    /// Known number of remaining open/unscanned sectors in the active survey target (`None` = use `min_sectors`).
    pub open_sectors: Option<usize>,
    /// Minimum aligned exposures required per contributed sector (default: 6).
    pub min_epochs_per_sector: usize,
    /// Reject contributor-supplied `verification.json` files inside untrusted PRs (default: true).
    pub forbid_untrusted_receipts: bool,
}

impl Default for BatchPolicy {
    fn default() -> Self {
        Self {
            min_sectors: DEFAULT_MIN_BATCH_SECTORS,
            min_open_fraction: DEFAULT_MIN_OPEN_FRACTION,
            open_sectors: None,
            min_epochs_per_sector: DEFAULT_MIN_EPOCHS_PER_SECTOR,
            forbid_untrusted_receipts: true,
        }
    }
}

impl BatchPolicy {
    pub fn required_min_sectors(&self) -> usize {
        let base = self.min_sectors.max(1);
        match self.open_sectors {
            Some(0) => 1,
            Some(open) => {
                let frac_req = ((open as f64 * self.min_open_fraction.clamp(0.01, 1.0)).ceil()
                    as usize)
                    .max(1);
                base.min(frac_req).min(open).max(1)
            }
            None => base,
        }
    }
}

/// Verification summary for a batched community contribution PR.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContributionBatchReport {
    pub passed: bool,
    pub shards_submitted: usize,
    pub unique_sectors: usize,
    pub required_min_sectors: usize,
    pub min_epochs_per_sector: usize,
    pub total_bytes: u64,
    pub batch_errors: Vec<String>,
    pub shard_reports: Vec<ContributionVerifyReport>,
}

/// Summary returned by offline fleet-wide `reanalyze-inventory`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReanalyzeInventoryReport {
    pub detection_version: String,
    pub profile_version: String,
    pub shards_reanalyzed: usize,
    pub scratch_bytes_freed: u64,
    pub elapsed_sec: f64,
    pub inventory: CommunityInventory,
}

/// One verified sector record inside `inventory/community_inventory.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InventorySector {
    pub sector_id: String,
    pub region_id: String,
    pub region_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tile_gx: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tile_gy: Option<u32>,
    pub filter: Option<String>,
    pub detector: Option<String>,
    pub ra_v1: Option<f64>,
    pub dec_v1: Option<f64>,
    pub epochs_count: usize,
    /// Number of alignment-accepted epochs carrying verified `RCTD1` transient artifacts
    /// (`0` for older pre-`RCTD1` shards, marking them eligible for asteroid/supernova refill!).
    #[serde(default)]
    pub transient_epochs_count: usize,
    pub master_stars_count: usize,
    pub time_span_hours: f64,
    pub profile_digest: String,
    pub catalog_digest: String,
    pub snapshot_digest: String,
    #[serde(default)]
    pub detection_version: String,
    pub trust_tier: String,
    pub contributors: Vec<String>,
    pub shard_path: String,
    /// Priority Level 1: active planet candidates still in the running (PASS, no catalog veto).
    #[serde(default)]
    pub p1_active_candidates: usize,
    /// Priority Level 2: unexplained dimming / variability signals (PASS, uncataloged, not yet classified as planet/EB).
    #[serde(default)]
    pub p2_unexplained_signals: usize,
    /// Priority Level 3: dimming effects actively ruled out as a planet (EB / BLENDED_BINARY / CHECK_CENTROID / etc.,
    /// kept on P3 so additional epochs can catch false rejections and rediscover real planets).
    #[serde(default)]
    pub p3_ruled_out_signals: usize,
}

/// Counts `(p1_active_candidates, p2_unexplained_signals, p3_ruled_out_signals)` for a sector's
/// `ProofPacket` list and optional matching `CandidateRegistry`.
pub fn classify_sector_priority_counts(
    packets: &[crate::timeseries::ProofPacket],
    reg: Option<&CandidateRegistry>,
) -> (usize, usize, usize) {
    let reg_map: BTreeMap<usize, &_> = reg
        .map(|r| r.entries.iter().map(|e| (e.star_id, e)).collect())
        .unwrap_or_default();
    let mut p1 = 0usize;
    let mut p2 = 0usize;
    let mut p3 = 0usize;
    for p in packets {
        let re = reg_map.get(&p.star_id).copied();
        let vsx_known = re
            .and_then(|e| e.vsx.as_ref())
            .is_some_and(|v| v.sep_arcsec <= 1.5);
        let gaia_var = re.and_then(|e| e.gaia_dr3.as_ref()).is_some_and(|g| {
            g.sep_arcsec <= 0.5
                && g.phot_variable_flag
                    .as_deref()
                    .is_some_and(|f| f.eq_ignore_ascii_case("VARIABLE"))
        });
        if vsx_known || gaia_var {
            continue;
        }
        let conf_str = p.confidence.as_deref().unwrap_or("");
        let is_vetoed = conf_str.eq_ignore_ascii_case("VETOED")
            || conf_str.eq_ignore_ascii_case("INSUFFICIENT");
        let pass = p.vetting_status == "PASS" && !is_vetoed;
        let is_planet = matches!(
            p.classification.as_str(),
            "transit_candidate" | "microlensing_planet_candidate" | "microlensing_candidate"
        ) || matches!(
            p.discovery_group,
            Some(
                crate::planet::DiscoveryGroup::PlanetOrLens
                    | crate::planet::DiscoveryGroup::ExplosionTransient
            )
        );
        let is_eb = p.classification == "eclipsing_binary"
            || matches!(
                p.discovery_group,
                Some(crate::planet::DiscoveryGroup::EclipsingBinary)
            );
        if pass && is_planet {
            p1 += 1;
        } else if pass && !is_eb {
            p2 += 1;
        } else {
            // Actively ruled out (eclipsing_binary, BLENDED_BINARY, CHECK_CENTROID, EPOCH_SYSTEMATIC, etc.)
            p3 += 1;
        }
    }
    (p1, p2, p3)
}

/// One verified discovery/known-system record inside `inventory/community_inventory.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryDiscovery {
    pub id: String,
    pub sector_id: String,
    pub region_id: String,
    pub star_id: usize,
    pub name: String,
    pub candidate_id: String,
    pub classification: String,
    pub tier: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovery_group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_badge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub novelty_status: Option<String>,
    /// Observational confidence tier (`"HIGH"`, `"MEDIUM"`, or `"LOW"`) emitted by
    /// `src/confidence.rs`. Hard-vetoed packets are excluded from inventory publication.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub confidence_reasons: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence_policy_version: Option<u32>,
    pub ra_deg: f64,
    pub dec_deg: f64,
    pub median_ab_mag: f32,
    pub epoch_count: usize,
    pub trust_tier: String,
    pub contributor: String,
}

/// One confirmed moving Solar System object (Group 2) linked offline from `transients/*.rctd1.lz4`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryMover {
    pub id: String,
    pub sector_id: String,
    pub region_id: String,
    pub track_id: usize,
    pub detector: String,
    pub detections: usize,
    pub speed_arcsec_hr: f64,
    pub total_disp_arcsec: f64,
    pub linear_rms_arcsec: f64,
    pub median_snr: f32,
    pub start_ra_deg: f64,
    pub start_dec_deg: f64,
    pub end_ra_deg: f64,
    pub end_dec_deg: f64,
    pub discovery_group: String,
    pub evidence_badge: String,
    pub novelty_status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub confidence_reasons: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence_policy_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orbital_regime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threat_class: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked_sectors: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked_detectors: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked_contributors: Vec<String>,
    pub contributor: String,
}

/// One new-source explosion / nova / extragalactic transient (Group 3) from `analysis/new_sources.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryTransient {
    pub id: String,
    pub sector_id: String,
    pub region_id: String,
    pub transient_id: usize,
    pub detector: String,
    pub ra_deg: f64,
    pub dec_deg: f64,
    pub peak_snr: f32,
    pub median_flux: f32,
    pub n_detections: usize,
    pub near_extended_host: bool,
    pub is_new_source: bool,
    pub discovery_group: String,
    pub evidence_badge: String,
    pub novelty_status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub confidence_reasons: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence_policy_version: Option<u32>,
    pub contributor: String,
}

/// One archive directory skipped during inventory construction (with explicit diagnostic reason).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedShard {
    pub path: String,
    pub reason: String,
}

/// Canonical machine-readable community progress index (`inventory/community_inventory.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommunityInventory {
    pub schema_version: u32,
    pub repo: String,
    pub profile_version: String,
    pub profile_digest: String,
    #[serde(default)]
    pub detection_version: String,
    pub updated_at: String,
    pub total_sectors: usize,
    pub total_epochs: usize,
    pub total_stars_tracked: usize,
    pub total_planet_candidates: usize,
    pub total_known_systems: usize,
    /// Number of vetted follow-up candidates retained at `MEDIUM` observational confidence
    /// (physically real but cadence-limited or model-ambiguous; excluded from headline `HIGH` counts).
    #[serde(default)]
    pub total_medium_confidence: usize,
    /// Number of sparse-epoch vetted signals retained at `LOW` confidence for priority follow-up
    /// (not dropped, and excluded from headline discovery counts until reaching >=16 epochs).
    #[serde(default)]
    pub total_low_confidence: usize,
    /// Headline `HIGH`-confidence counts per discovery group (mirrors `group_counts_high`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub group_counts: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub group_counts_high: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub group_counts_medium: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub group_counts_low: BTreeMap<String, usize>,
    pub contributors: Vec<String>,
    pub sectors: Vec<InventorySector>,
    pub discoveries: Vec<InventoryDiscovery>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub movers: Vec<InventoryMover>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transients: Vec<InventoryTransient>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped_shards: Vec<SkippedShard>,
}

/// Result of syncing the local inventory against GitHub.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InventorySyncReport {
    pub source_url: String,
    pub status: String,
    pub etag: Option<String>,
    pub total_sectors: usize,
    pub total_epochs: usize,
    pub total_stars_tracked: usize,
    pub total_planet_candidates: usize,
    pub total_known_systems: usize,
    pub new_sectors_found: Vec<String>,
    pub updated_at: String,
}

/// Pure-Rust UTC calendar conversion (Howard Hinnant's civil-from-days algorithm, zero external crates).
/// Works identically on macOS, Linux, and Windows without calling `date`.
fn civil_from_unix_secs(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = (secs % 86_400) as u32;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32, hour, min, sec)
}

fn utc_date_only() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (y, m, d, _, _, _) = civil_from_unix_secs(secs);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Returns current UTC timestamp in ISO-8601 format (`YYYY-MM-DDTHH:MM:SSZ`) without invoking external tools.
pub fn utc_iso_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (y, m, d, hh, mm, ss) = civil_from_unix_secs(secs);
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

pub fn check_shard_size_limits(root: &Path) -> io::Result<(u64, Vec<String>)> {
    let mut total = 0u64;
    let mut errs = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let md = fs::symlink_metadata(&path)?;
            if md.file_type().is_symlink() {
                errs.push(format!(
                    "Symlinks are forbidden in contribution shards: {}",
                    path.display()
                ));
                continue;
            }
            if md.is_dir() {
                if path.file_name().and_then(|s| s.to_str()) == Some("raw") {
                    errs.push(
                        "Raw .asdf directory must not be included in contribution shards"
                            .to_string(),
                    );
                    continue;
                }
                stack.push(path);
            } else if md.is_file() {
                let len = md.len();
                if len > MAX_CONTRIBUTION_FILE_BYTES {
                    errs.push(format!(
                        "File {} exceeds per-file limit ({} > {} bytes)",
                        path.display(),
                        len,
                        MAX_CONTRIBUTION_FILE_BYTES
                    ));
                }
                total = total.saturating_add(len);
            }
        }
    }
    if total > MAX_CONTRIBUTION_TOTAL_BYTES {
        errs.push(format!(
            "Shard total size {} exceeds {} byte limit",
            total, MAX_CONTRIBUTION_TOTAL_BYTES
        ));
    }
    Ok((total, errs))
}

fn packets_claim_planet(packets: &[ProofPacket], reg: Option<&CandidateRegistry>) -> bool {
    let reg_map: BTreeMap<usize, &str> = reg
        .map(|r| {
            r.entries
                .iter()
                .map(|e| (e.star_id, e.novelty_status.as_str()))
                .collect()
        })
        .unwrap_or_default();
    packets.iter().any(|p| {
        if p.vetting_status != "PASS" {
            return false;
        }
        let is_planet_cls = p.classification == "transit_candidate"
            || p.classification == "microlensing_planet_candidate";
        let claims_confirmed = reg_map
            .get(&p.star_id)
            .is_some_and(|&n| n == "CONFIRMED_EXOPLANET_REDETECTED");
        is_planet_cls || claims_confirmed
    })
}

fn normalize_lexical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(comp);
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn canonicalize_maybe_missing(path: &Path) -> io::Result<PathBuf> {
    if path.exists() {
        return fs::canonicalize(path);
    }
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let norm = normalize_lexical(&abs);
    if norm.exists() {
        return fs::canonicalize(&norm);
    }
    let mut missing_suffix = Vec::new();
    let mut cur = norm.as_path();
    while !cur.exists() {
        if let Some(name) = cur.file_name() {
            missing_suffix.push(name.to_os_string());
        } else {
            break;
        }
        match cur.parent() {
            Some(p) => cur = p,
            None => break,
        }
    }
    let mut base = if cur.exists() {
        fs::canonicalize(cur)?
    } else {
        cur.to_path_buf()
    };
    for comp in missing_suffix.into_iter().rev() {
        base.push(comp);
    }
    Ok(base)
}

struct StageDirGuard {
    path: Option<PathBuf>,
}

impl StageDirGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }
    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for StageDirGuard {
    fn drop(&mut self) {
        if let Some(p) = self.path.take() {
            let _ = fs::remove_dir_all(p);
        }
    }
}

/// Exports a strictly sanitized, privacy-stripped, zero-trust Contribution Shard ready for a GitHub PR.
/// Refuses to overwrite non-empty or overlapping directories unless `force` is enabled via
/// `export_contribution_shard_with_options`.
pub fn export_contribution_shard(
    archive_dir: &Path,
    out_dir: &Path,
    contributor: &str,
    sector_id: &str,
    region_id: &str,
    tile_gx: Option<u32>,
    tile_gy: Option<u32>,
) -> io::Result<ContributionMetadata> {
    export_contribution_shard_with_options(
        archive_dir,
        out_dir,
        contributor,
        sector_id,
        region_id,
        tile_gx,
        tile_gy,
        false,
    )
}

/// Exports a sanitized Contribution Shard using atomic staging, overlap guards, optional `--force`
/// overwrite protection, and pre-commit `RomanArchive::validate()` verification.
/// Validates that exporting `archive_dir` into `out_dir` will not overlap the source archive
/// or overwrite an occupied/unrelated directory (strictly verifying shard ownership under `force`).
pub fn preflight_export_destination(
    archive_dir: &Path,
    out_dir: &Path,
    force: bool,
) -> io::Result<()> {
    let src_canon = fs::canonicalize(archive_dir)?;
    let out_canon = canonicalize_maybe_missing(out_dir)?;
    if out_canon == src_canon
        || out_canon.starts_with(&src_canon)
        || src_canon.starts_with(&out_canon)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Output directory '{}' overlaps source archive '{}'; refusing destructive export",
                out_dir.display(),
                archive_dir.display()
            ),
        ));
    }

    if out_dir.exists() {
        let md = fs::symlink_metadata(out_dir)?;
        if md.file_type().is_symlink() || !md.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!(
                    "Output path '{}' exists and is not a regular directory",
                    out_dir.display()
                ),
            ));
        }
        let is_non_empty = fs::read_dir(out_dir)?.next().is_some();
        if is_non_empty && !force {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!(
                    "Output directory '{}' is not empty; pass --force to overwrite an existing shard",
                    out_dir.display()
                ),
            ));
        }
        if is_non_empty {
            // Strictly require a valid existing contribution shard (MUST have parseable
            // `contribution.json` AND zero symlinks or foreign files anywhere in the tree)
            // before allowing --force!
            let contrib_path = out_dir.join("contribution.json");
            let valid_existing_shard = contrib_path.is_file()
                && fs::read(&contrib_path)
                    .ok()
                    .and_then(|b| serde_json::from_slice::<ContributionMetadata>(&b).ok())
                    .is_some_and(|m| m.schema_version == 1);
            let foreign_reason = find_foreign_shard_entry(out_dir)?;
            if !valid_existing_shard || foreign_reason.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "Refusing to overwrite populated directory '{}' even with --force ({})",
                        out_dir.display(),
                        foreign_reason
                            .unwrap_or_else(|| "missing valid contribution.json".to_string())
                    ),
                ));
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn export_contribution_shard_with_options(
    archive_dir: &Path,
    out_dir: &Path,
    contributor: &str,
    sector_id: &str,
    region_id: &str,
    tile_gx: Option<u32>,
    tile_gy: Option<u32>,
    force: bool,
) -> io::Result<ContributionMetadata> {
    export_contribution_shard_internal(
        archive_dir,
        out_dir,
        contributor,
        sector_id,
        region_id,
        tile_gx,
        tile_gy,
        force,
        false,
    )
}

/// Exports a validated thin contribution shard (`manifest.json`, `contribution.json`, and
/// sanitized `analysis/*` only — no binary `epochs/` or `catalog.rcc1` copy). Designed for
/// uncapped cloud/archival runs where raw binary epochs exceed the 128 MiB GitHub PR cap.
#[allow(clippy::too_many_arguments)]
pub fn export_contribution_shard_thin_with_options(
    archive_dir: &Path,
    out_dir: &Path,
    contributor: &str,
    sector_id: &str,
    region_id: &str,
    tile_gx: Option<u32>,
    tile_gy: Option<u32>,
    force: bool,
) -> io::Result<ContributionMetadata> {
    export_contribution_shard_internal(
        archive_dir,
        out_dir,
        contributor,
        sector_id,
        region_id,
        tile_gx,
        tile_gy,
        force,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn export_contribution_shard_internal(
    archive_dir: &Path,
    out_dir: &Path,
    contributor: &str,
    sector_id: &str,
    region_id: &str,
    tile_gx: Option<u32>,
    tile_gy: Option<u32>,
    force: bool,
    thin: bool,
) -> io::Result<ContributionMetadata> {
    if !is_valid_handle(contributor) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Invalid contributor handle '{contributor}': must be 1-24 ASCII [A-Za-z0-9_-]"),
        ));
    }
    if !is_valid_handle(sector_id) || !is_valid_handle(region_id) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "sector_id and region_id must be 1-24 ASCII [A-Za-z0-9_-]",
        ));
    }

    let src = RomanArchive::open_existing(archive_dir)?;
    preflight_export_destination(archive_dir, out_dir, force)?;

    let val = src.validate()?;
    if !val.valid {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Archive failed validation before export: {:?}", val.errors),
        ));
    }
    let manifest = src.load_manifest()?;
    let expected_profile = ExtractionProfile::for_manifest_profile(&manifest.extraction_profile);
    let expected_digest = expected_profile.digest();
    if manifest.profile_digest != expected_digest
        || !ExtractionProfile::is_accepted_canonical_digest(&manifest.profile_digest)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Archive profile_digest {} does not match an accepted canonical profile (expected {} for cap={} dumo={} or uncapped {})",
                manifest.profile_digest,
                expected_digest,
                expected_profile.max_stars_cap,
                expected_profile.use_dumo,
                ExtractionProfile::for_max_stars(crate::archive::UNCAPPED_MAX_STARS).digest()
            ),
        ));
    }
    for ep in &manifest.epochs {
        if !is_official_stsci_uri(&ep.source_uri) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "Epoch {} has non-official sourceUri '{}' (only {OFFICIAL_STSCI_PREFIX}...asdf is accepted for community sharing)",
                    ep.obs_id, ep.source_uri
                ),
            ));
        }
    }

    let out_parent = out_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(out_parent)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let stage_dir = out_parent.join(format!(
        ".export_stage_{}_{}_{}",
        sector_id,
        std::process::id(),
        nanos
    ));
    let _ = fs::remove_dir_all(&stage_dir);
    let mut stage_guard = StageDirGuard::new(stage_dir.clone());
    fs::create_dir_all(stage_dir.join("analysis"))?;

    // Copy canonical manifest (+ catalog & compressed epoch shards unless `--thin`!).
    fs::copy(
        archive_dir.join("manifest.json"),
        stage_dir.join("manifest.json"),
    )?;
    if !thin {
        fs::create_dir_all(stage_dir.join("epochs"))?;
        for cat_name in ["catalog.rcc1", "catalog.json"] {
            let p = archive_dir.join(cat_name);
            if p.exists() {
                fs::copy(&p, stage_dir.join(cat_name))?;
            }
        }
        for ep in &manifest.epochs {
            let src_ep = src.resolve_safe_rel(&ep.epoch_file)?;
            let dst_ep = stage_dir.join(&ep.epoch_file);
            if let Some(parent) = dst_ep.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&src_ep, &dst_ep)?;
            if let Some(ref sf) = ep.stamp_file {
                let src_st = src.resolve_safe_rel(sf)?;
                let dst_st = stage_dir.join(sf);
                if let Some(parent) = dst_st.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(&src_st, &dst_st)?;
            }
            if let Some(ref tf) = ep.transient_file {
                let src_tr = src.resolve_safe_rel(tf)?;
                let dst_tr = stage_dir.join(tf);
                if let Some(parent) = dst_tr.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(&src_tr, &dst_tr)?;
            }
        }
    }

    // Copy sanitized analysis artifacts (NEVER local `_ref_diff.rcr1.lz4` or `raw/`!)
    let mut packets: Vec<ProofPacket> = Vec::new();
    let pp_src = archive_dir.join("analysis").join("proof_packets.json");
    if pp_src.exists() {
        let bytes = fs::read(&pp_src)?;
        packets = serde_json::from_slice(&bytes).unwrap_or_default();
        fs::write(stage_dir.join("analysis").join("proof_packets.json"), bytes)?;
    }
    for extra_analysis in [
        "candidate_stamps.json",
        "movers.json",
        "movers.ades.psv",
        "new_sources.json",
    ] {
        let p = archive_dir.join("analysis").join(extra_analysis);
        if p.exists() {
            fs::copy(&p, stage_dir.join("analysis").join(extra_analysis))?;
        }
    }
    let mut reg_opt: Option<CandidateRegistry> = None;
    let reg_src = archive_dir.join("analysis").join("candidate_registry.json");
    if reg_src.exists() {
        if let Ok(mut reg) = serde_json::from_slice::<CandidateRegistry>(&fs::read(&reg_src)?) {
            // Strip absolute local filesystem path for privacy!
            reg.archive_dir = format!("contributions/{sector_id}/{contributor}");
            fs::write(
                stage_dir.join("analysis").join("candidate_registry.json"),
                serde_json::to_vec_pretty(&reg).map_err(io::Error::other)?,
            )?;
            reg_opt = Some(reg);
        }
    }

    // Validate the staged shard BEFORE moving into `out_dir` so full exported shards are
    // guaranteed self-consistent (thin shards were already validated on the full source archive).
    if !thin {
        let staged_arc = RomanArchive::open_existing(&stage_dir)?;
        let staged_val = staged_arc.validate()?;
        if !staged_val.valid {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "Exported shard failed post-copy validation: {:?}",
                    staged_val.errors
                ),
            ));
        }
    }

    let claims_planet = packets_claim_planet(&packets, reg_opt.as_ref());
    let (pre_total_bytes, _) = check_shard_size_limits(&stage_dir)?;

    let mut meta = ContributionMetadata {
        schema_version: 1,
        sector_id: sector_id.to_string(),
        region_id: region_id.to_string(),
        tile_gx,
        tile_gy,
        contributor: contributor.to_string(),
        exported_date_utc: utc_date_only(),
        profile_version: manifest.extraction_profile.algorithm_version.clone(),
        profile_digest: manifest.profile_digest.clone(),
        catalog_digest: manifest.catalog_digest.clone(),
        snapshot_digest: manifest.snapshot_digest.clone(),
        filter: manifest.filter.clone(),
        detector: manifest.detector.clone(),
        epochs_count: manifest.epochs.len(),
        master_stars_count: manifest.master_stars_count,
        time_span_hours: manifest.time_span_hours(),
        claims_planet_candidate: claims_planet,
        total_bytes: pre_total_bytes,
    };

    let meta_path = stage_dir.join("contribution.json");
    let meta_bytes_est = serde_json::to_vec_pretty(&meta).map_err(io::Error::other)?;
    meta.total_bytes = pre_total_bytes + meta_bytes_est.len() as u64;
    fs::write(
        &meta_path,
        serde_json::to_vec_pretty(&meta).map_err(io::Error::other)?,
    )?;

    // Post-`contribution.json` hard-limit recheck: enforces GitHub PR byte caps for standard
    // full shards while always enforcing symlink/raw security checks and exact `meta.total_bytes`.
    let (final_total_bytes, final_size_errs) = check_shard_size_limits(&stage_dir)?;
    let effective_errs = |errs: Vec<String>| -> Vec<String> {
        if thin {
            errs.into_iter()
                .filter(|e| !e.contains("exceeds"))
                .collect()
        } else {
            errs
        }
    };
    if final_total_bytes != meta.total_bytes {
        meta.total_bytes = final_total_bytes;
        fs::write(
            &meta_path,
            serde_json::to_vec_pretty(&meta).map_err(io::Error::other)?,
        )?;
        let (recheck_bytes, recheck_errs) = check_shard_size_limits(&stage_dir)?;
        let recheck_errs = effective_errs(recheck_errs);
        if !recheck_errs.is_empty() {
            let hint = if manifest.stamps_archived {
                " (hint: ingest without --stamps or pass --thin for uncapped cloud/archival exports)"
            } else {
                " (hint: pass --thin to export metadata and analysis JSON without copying binary epochs)"
            };
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}{hint}", recheck_errs.join("; ")),
            ));
        }
        meta.total_bytes = recheck_bytes;
    } else {
        let final_size_errs = effective_errs(final_size_errs);
        if !final_size_errs.is_empty() {
            let hint = if manifest.stamps_archived {
                " (hint: ingest without --stamps or pass --thin for uncapped cloud/archival exports)"
            } else {
                " (hint: pass --thin to export metadata and analysis JSON without copying binary epochs)"
            };
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}{hint}", final_size_errs.join("; ")),
            ));
        }
    }

    // Commit staged shard into `out_dir` with recoverable backup swap (never delete `out_dir`
    // before the replacement succeeds!).
    if out_dir.exists() {
        let backup_dir = out_parent.join(format!(
            ".export_backup_{}_{}_{}",
            sector_id,
            std::process::id(),
            nanos
        ));
        let _ = fs::remove_dir_all(&backup_dir);
        fs::rename(out_dir, &backup_dir)?;
        if let Err(e) = fs::rename(&stage_dir, out_dir) {
            let _ = fs::rename(&backup_dir, out_dir);
            return Err(e);
        }
        stage_guard.disarm();
        let _ = fs::remove_dir_all(&backup_dir);
    } else {
        fs::rename(&stage_dir, out_dir)?;
        stage_guard.disarm();
    }

    Ok(meta)
}

fn find_foreign_shard_entry(shard_root: &Path) -> io::Result<Option<String>> {
    const ALLOWED_ROOT_FILES: &[&str] = &[
        "contribution.json",
        "manifest.json",
        "catalog.rcc1",
        "catalog.json",
        "verification.json",
        "blob_ref.json",
    ];
    const ALLOWED_ANALYSIS_FILES: &[&str] = &[
        "proof_packets.json",
        "candidate_registry.json",
        "candidate_stamps.json",
        "run_summary.json",
        "lightcurves.csv",
        "movers.json",
        "movers.ades.psv",
        "new_sources.json",
    ];

    // Load the existing shard's manifest so `epochs/`, `stamps/`, and `transients/` require EXACT
    // manifest membership (never allowing unlisted files that merely share a suffix!).
    let existing_manifest = RomanArchive::open_existing(shard_root)
        .and_then(|a| a.load_manifest())
        .ok();
    let Some(manifest) = existing_manifest else {
        return Ok(Some(
            "missing or unreadable existing manifest.json".to_string(),
        ));
    };
    let mut allowed_epoch_names = BTreeSet::<String>::new();
    let mut allowed_stamp_names = BTreeSet::<String>::new();
    let mut allowed_transient_names = BTreeSet::<String>::new();
    for ep in &manifest.epochs {
        if let Some(name) = Path::new(&ep.epoch_file)
            .file_name()
            .and_then(|s| s.to_str())
        {
            if ep.epoch_file == format!("epochs/{name}") {
                allowed_epoch_names.insert(name.to_string());
            }
        }
        if let Some(ref sf) = ep.stamp_file {
            if let Some(name) = Path::new(sf).file_name().and_then(|s| s.to_str()) {
                if *sf == format!("stamps/{name}") {
                    allowed_stamp_names.insert(name.to_string());
                }
            }
        }
        if let Some(ref tf) = ep.transient_file {
            if let Some(name) = Path::new(tf).file_name().and_then(|s| s.to_str()) {
                if *tf == format!("transients/{name}") {
                    allowed_transient_names.insert(name.to_string());
                }
            }
        }
    }

    for entry in fs::read_dir(shard_root)? {
        let entry = entry?;
        let p = entry.path();
        let md = fs::symlink_metadata(&p)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if md.file_type().is_symlink() {
            return Ok(Some(format!("contains symlink '{name}'")));
        }
        if md.is_file() {
            if !ALLOWED_ROOT_FILES.contains(&name.as_str()) {
                return Ok(Some(format!("contains non-shard file '{name}'")));
            }
            continue;
        }
        if md.is_dir()
            && matches!(
                name.as_str(),
                "epochs" | "stamps" | "transients" | "analysis"
            )
        {
            for sub in fs::read_dir(&p)? {
                let sub = sub?;
                let sp = sub.path();
                let smd = fs::symlink_metadata(&sp)?;
                let sname = sub.file_name().to_string_lossy().into_owned();
                if smd.file_type().is_symlink() || !smd.is_file() {
                    return Ok(Some(format!(
                        "contains unexpected nested entry '{name}/{sname}'"
                    )));
                }
                let allowed = match name.as_str() {
                    "epochs" => allowed_epoch_names.contains(&sname),
                    "stamps" => allowed_stamp_names.contains(&sname),
                    "transients" => allowed_transient_names.contains(&sname),
                    "analysis" => ALLOWED_ANALYSIS_FILES.contains(&sname.as_str()),
                    _ => false,
                };
                if !allowed {
                    return Ok(Some(format!(
                        "contains unlisted nested file '{name}/{sname}'"
                    )));
                }
            }
            continue;
        }
        return Ok(Some(format!("contains non-shard entry '{name}'")));
    }
    Ok(None)
}

fn extract_detector_token(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    for i in 0..bytes.len().saturating_sub(4) {
        if &bytes[i..i + 3] == b"wfi"
            && bytes[i + 3].is_ascii_digit()
            && bytes[i + 4].is_ascii_digit()
        {
            return Some(lower[i..i + 5].to_ascii_uppercase());
        }
    }
    None
}

/// Zero-trust verifier run by GitHub Actions CI (and locally) on any untrusted Contribution Shard.
/// Enforces STScI S3 origin allowlist, size bounds, canonical profile digest, SHA-256 integrity,
/// offline reanalysis consistency, and deterministic NASA S3 replay (when `replay_sample > 0`,
/// automatically forcing 100% full-epoch replay whenever any planet candidate is claimed!).
/// Passing `replay_sample == 0` performs strictly offline preflight verification with zero network I/O.
pub fn verify_contribution_shard(
    shard_dir: &Path,
    replay_sample: usize,
) -> io::Result<ContributionVerifyReport> {
    verify_contribution_shard_inner(shard_dir, replay_sample, replay_sample > 0)
}

fn verify_contribution_shard_inner(
    shard_dir: &Path,
    replay_sample: usize,
    allow_network_replay: bool,
) -> io::Result<ContributionVerifyReport> {
    let mut errors = Vec::new();
    let meta_path = shard_dir.join("contribution.json");
    let meta: ContributionMetadata =
        serde_json::from_slice(&fs::read(&meta_path).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Missing or unreadable contribution.json: {e}"),
            )
        })?)
        .map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("contribution.json: {e}"),
            )
        })?;

    if !is_valid_handle(&meta.contributor) {
        errors.push(format!(
            "Invalid contributor handle: '{}'",
            meta.contributor
        ));
    }
    if !is_valid_handle(&meta.sector_id) || !is_valid_handle(&meta.region_id) {
        errors.push("Invalid sector_id or region_id".to_string());
    }

    let (total_bytes, size_errs) = check_shard_size_limits(shard_dir)?;
    let size_limits_ok = size_errs.is_empty();
    errors.extend(size_errs);

    let archive = RomanArchive::open_existing(shard_dir)?;
    let val = archive.validate()?;
    let structural_valid = val.valid;
    if !structural_valid {
        errors.extend(val.errors);
    }

    let manifest = archive.load_manifest()?;
    let expected_manifest_digest =
        ExtractionProfile::for_manifest_profile(&manifest.extraction_profile).digest();
    // Enforce cap consistency: a 10k-truncated catalog relabeled as uncapped (cap=0 where
    // totalDetectedRefStars > masterStarsCount) or a catalog exceeding its declared cap is invalid!
    let cap_consistent = if manifest.extraction_profile.max_stars_cap == 0 {
        manifest.total_detected_ref_stars == 0
            || manifest.master_stars_count >= manifest.total_detected_ref_stars
    } else {
        manifest.master_stars_count <= manifest.extraction_profile.max_stars_cap
    };
    let profile_match_ok = manifest.profile_digest == expected_manifest_digest
        && ExtractionProfile::is_accepted_canonical_digest(&manifest.profile_digest)
        && cap_consistent
        && meta.profile_digest == manifest.profile_digest
        && meta.catalog_digest == manifest.catalog_digest
        && meta.snapshot_digest == manifest.snapshot_digest;
    if !profile_match_ok {
        errors.push(format!(
            "Digest/profile mismatch: manifest={} meta={} expected={} cap_consistent={}",
            manifest.profile_digest, meta.profile_digest, expected_manifest_digest, cap_consistent
        ));
    }

    // Require complete, consistent identity metadata (detector, filter, digests, master_obs_id)
    let man_det = manifest
        .detector
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let meta_det = meta
        .detector
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match (man_det, meta_det) {
        (Some(md), Some(cd)) => {
            if !md.eq_ignore_ascii_case(cd) {
                errors.push(format!(
                    "Detector mismatch between manifest ('{md}') and contribution.json ('{cd}')"
                ));
            }
            if let Some(sec_det) = extract_detector_token(&meta.sector_id) {
                if !sec_det.eq_ignore_ascii_case(md) {
                    errors.push(format!(
                        "Sector ID '{}' names detector {} but manifest detector is {}",
                        meta.sector_id, sec_det, md
                    ));
                }
            }
        }
        _ => {
            errors.push(
                "Missing required detector metadata in manifest.json or contribution.json"
                    .to_string(),
            );
        }
    }
    let man_filt = manifest
        .filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let meta_filt = meta
        .filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match (man_filt, meta_filt) {
        (Some(mf), Some(cf)) => {
            if !mf.eq_ignore_ascii_case(cf) {
                errors.push(format!(
                    "Filter mismatch between manifest ('{mf}') and contribution.json ('{cf}')"
                ));
            }
        }
        _ => {
            errors.push(
                "Missing required filter metadata in manifest.json or contribution.json"
                    .to_string(),
            );
        }
    }
    if manifest.master_obs_id.trim().is_empty()
        || manifest.catalog_digest.trim().is_empty()
        || manifest.snapshot_digest.trim().is_empty()
    {
        errors.push(
            "Archive manifest is missing required master_obs_id, catalog_digest, or snapshot_digest"
                .to_string(),
        );
    }

    let canonical_spec = {
        let base_sec = meta
            .sector_id
            .strip_suffix("_21h")
            .unwrap_or(&meta.sector_id);
        crate::batch::canonical_survey_sectors(None)
            .into_iter()
            .find(|s| s.sector_id.eq_ignore_ascii_case(base_sec))
    };

    let mut origin_allowlist_ok = !manifest.epochs.is_empty();
    for ep in &manifest.epochs {
        if !is_official_stsci_uri(&ep.source_uri) {
            origin_allowlist_ok = false;
            errors.push(format!(
                "Disallowed non-STScI sourceUri on {}: {}",
                ep.obs_id, ep.source_uri
            ));
            continue;
        }
        if let Some(ref spec) = canonical_spec {
            let s3_key = ep
                .source_uri
                .strip_prefix("https://stpubdata.s3.amazonaws.com/")
                .unwrap_or("");
            if !crate::batch::matches_sector_pointing(spec, s3_key) {
                errors.push(format!(
                    "Exposure {} ({}) does not match canonical field/pointing for sector '{}'",
                    ep.obs_id, s3_key, meta.sector_id
                ));
            }
        }
    }

    // Validate optional contributor-supplied `analysis/candidate_stamps.json` schema & bounds
    let cand_stamps_path = shard_dir.join("analysis").join("candidate_stamps.json");
    if cand_stamps_path.exists() {
        let valid_obs: BTreeSet<&str> = manifest.epochs.iter().map(|e| e.obs_id.as_str()).collect();
        match fs::read(&cand_stamps_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<crate::timeseries::CandidateStampStore>(&b).ok())
        {
            None => {
                errors.push("Malformed analysis/candidate_stamps.json".to_string());
            }
            Some(store) => {
                if store.schema_version != 1 || store.stamp_size != crate::timeseries::STAMP_SIZE {
                    errors.push(format!(
                        "Unsupported candidate_stamps.json schemaVersion={} stampSize={}",
                        store.schema_version, store.stamp_size
                    ));
                }
                let expected_len = crate::timeseries::STAMP_SIZE * crate::timeseries::STAMP_SIZE;
                let catalog_star_ids: Option<BTreeSet<usize>> = archive
                    .load_catalog()
                    .ok()
                    .map(|cat| cat.into_iter().map(|s| s.id).collect());
                for (&sid, by_obs) in &store.stars {
                    let valid_id = match catalog_star_ids.as_ref() {
                        Some(ids) => ids.contains(&sid),
                        None => sid < manifest.master_stars_count,
                    };
                    if !valid_id {
                        errors.push(format!(
                            "candidate_stamps.json star_id {} not found in archive catalog (count={})",
                            sid, manifest.master_stars_count
                        ));
                    }
                    for (oid, pix) in by_obs {
                        if !valid_obs.contains(oid.as_str()) {
                            errors.push(format!(
                                "candidate_stamps.json references unknown obsId '{oid}' for star #{sid}"
                            ));
                        }
                        if pix.len() != expected_len || !pix.iter().all(|v| v.is_finite()) {
                            errors.push(format!(
                                "candidate_stamps.json invalid pixel frame for star #{sid} obs '{oid}'"
                            ));
                        }
                    }
                }
            }
        }
    }

    // Independently re-run offline r25 reanalysis to check whether real data produces any planet candidate!
    let mut verified_planet_candidates = 0usize;
    let mut verified_known_variables = 0usize;
    let mut full_replay_required = meta.claims_planet_candidate;

    if structural_valid {
        let re_cfg = ReanalyzeConfig {
            aperture: ApertureChoice::R25,
            write_outputs: false,
            ..Default::default()
        };
        match reanalyze_archive(&archive, &re_cfg) {
            Ok((_sum, packets)) => {
                let reg: Option<CandidateRegistry> =
                    fs::read(shard_dir.join("analysis").join("candidate_registry.json"))
                        .ok()
                        .and_then(|b| serde_json::from_slice(&b).ok());
                if packets_claim_planet(&packets, reg.as_ref()) {
                    full_replay_required = true;
                }
                verified_planet_candidates = packets
                    .iter()
                    .filter(|p| {
                        p.vetting_status == "PASS"
                            && (p.classification == "transit_candidate"
                                || p.classification == "microlensing_planet_candidate")
                    })
                    .count();
                if let Some(r) = reg {
                    verified_known_variables = r.known_variables;
                }
            }
            Err(e) => {
                errors.push(format!("Offline reanalysis failed: {e}"));
            }
        }
    }

    // Perform deterministic NASA STScI S3 replay ONLY when network replay is enabled
    // (`allow_network_replay && replay_sample > 0`). When enabled and a planet is claimed,
    // automatically escalate to 100% full-epoch replay with bit-exact payload parity!
    let target_replay = if !allow_network_replay || replay_sample == 0 {
        0
    } else if full_replay_required {
        manifest.epochs.len()
    } else {
        replay_sample
    };
    let (epochs_replayed, replay_passed, all_exact) = if target_replay > 0
        && errors.is_empty()
        && structural_valid
        && origin_allowlist_ok
        && profile_match_ok
        && size_limits_ok
    {
        match verify_archive_with_replay(&archive, target_replay) {
            Ok(rep) => {
                let exact_all =
                    !rep.replays.is_empty() && rep.replays.iter().all(|r| r.exact_payload_match);
                let ok_replay = rep.replay_passed && (!full_replay_required || exact_all);
                if !rep.replay_passed {
                    errors.push(format!(
                        "STScI S3 deterministic replay failed ({} epochs replayed)",
                        rep.epochs_replayed
                    ));
                } else if full_replay_required && !exact_all {
                    errors.push(
                        "Planet-claim full-epoch replay requires bit-exact payload parity on every epoch"
                            .to_string(),
                    );
                }
                (rep.epochs_replayed, ok_replay, exact_all)
            }
            Err(e) => {
                errors.push(format!("STScI S3 replay error: {e}"));
                (0, false, false)
            }
        }
    } else {
        (0, target_replay == 0, false)
    };

    let passed = errors.is_empty()
        && origin_allowlist_ok
        && profile_match_ok
        && size_limits_ok
        && structural_valid
        && replay_passed;
    let trust_tier = if passed
        && full_replay_required
        && all_exact
        && epochs_replayed == manifest.epochs.len()
    {
        "full_replay_verified"
    } else if passed && epochs_replayed > 0 {
        "ci_replay_verified"
    } else if passed {
        "structural_verified"
    } else {
        "rejected"
    }
    .to_string();

    Ok(ContributionVerifyReport {
        shard_dir: shard_dir.display().to_string(),
        contributor: meta.contributor,
        sector_id: meta.sector_id,
        passed,
        trust_tier,
        origin_allowlist_ok,
        profile_match_ok,
        size_limits_ok,
        structural_valid,
        full_replay_required,
        epochs_replayed,
        replay_passed,
        verified_planet_candidates,
        verified_known_variables,
        total_bytes,
        errors,
    })
}

/// Writes a snapshot-bound `verification.json` receipt into an archive after live S3 replay succeeds.
pub fn write_verification_receipt(
    archive_dir: &Path,
    sector_id: &str,
    contributor: &str,
    replay_count: usize,
) -> io::Result<VerificationReceipt> {
    let archive = RomanArchive::open_existing(archive_dir)?;
    let val = archive.validate()?;
    if !val.valid {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Archive failed validation: {:?}", val.errors),
        ));
    }
    let manifest = archive.load_manifest()?;
    let expected_digest =
        ExtractionProfile::for_manifest_profile(&manifest.extraction_profile).digest();
    if manifest.profile_digest != expected_digest
        || !ExtractionProfile::is_accepted_canonical_digest(&manifest.profile_digest)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Archive profile_digest does not match an accepted canonical profile",
        ));
    }
    let rep = verify_archive_with_replay(&archive, replay_count.max(1))?;
    if !rep.replay_passed {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "STScI S3 deterministic replay failed; refusing to write verification receipt",
        ));
    }
    let all_exact = !rep.replays.is_empty() && rep.replays.iter().all(|r| r.exact_payload_match);
    let trust_tier = if all_exact && rep.epochs_replayed == manifest.epochs.len() {
        "full_replay_verified"
    } else {
        "ci_replay_verified"
    }
    .to_string();
    let receipt = VerificationReceipt {
        schema_version: 1,
        sector_id: sector_id.to_string(),
        contributor: contributor.to_string(),
        profile_digest: manifest.profile_digest,
        catalog_digest: manifest.catalog_digest,
        snapshot_digest: manifest.snapshot_digest,
        trust_tier,
        epochs_replayed: rep.epochs_replayed,
        all_exact_payload_match: all_exact,
        replay_passed: true,
        verified_at: utc_iso_now(),
    };
    fs::write(
        archive_dir.join("verification.json"),
        serde_json::to_vec_pretty(&receipt).map_err(io::Error::other)?,
    )?;
    Ok(receipt)
}

/// Persists a snapshot-bound `verification.json` directly from an already-passed
/// `ContributionVerifyReport` (avoids running a redundant second STScI S3 download in CI!).
pub fn write_verification_receipt_from_report(
    shard_dir: &Path,
    rep: &ContributionVerifyReport,
) -> io::Result<VerificationReceipt> {
    if !rep.passed || !rep.replay_passed || rep.epochs_replayed == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Refusing to write verification receipt for an unverified contribution report",
        ));
    }
    let archive = RomanArchive::open_existing(shard_dir)?;
    let manifest = archive.load_manifest()?;
    let expected_digest =
        ExtractionProfile::for_manifest_profile(&manifest.extraction_profile).digest();
    if manifest.profile_digest != expected_digest
        || !ExtractionProfile::is_accepted_canonical_digest(&manifest.profile_digest)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Archive profile_digest does not match an accepted canonical profile",
        ));
    }
    let receipt = VerificationReceipt {
        schema_version: 1,
        sector_id: rep.sector_id.clone(),
        contributor: rep.contributor.clone(),
        profile_digest: manifest.profile_digest,
        catalog_digest: manifest.catalog_digest,
        snapshot_digest: manifest.snapshot_digest,
        trust_tier: rep.trust_tier.clone(),
        epochs_replayed: rep.epochs_replayed,
        all_exact_payload_match: rep.trust_tier == "full_replay_verified",
        replay_passed: true,
        verified_at: utc_iso_now(),
    };
    fs::write(
        shard_dir.join("verification.json"),
        serde_json::to_vec_pretty(&receipt).map_err(io::Error::other)?,
    )?;
    Ok(receipt)
}

/// Verifies a full community PR contribution batch in two phases:
/// - **Phase 1 (Zero-network fail-fast preflight):** enforces untrusted receipt rejection,
///   duplicate sector checks, minimum distinct sectors / open-sector fraction, minimum aligned
///   exposures per sector, size bounds, STScI origin allowlist, cryptographic validation, and
///   offline reanalysis. If ANY policy or structural check fails, returns immediately with zero
///   STScI S3 network downloads.
/// - **Phase 2 (Deterministic STScI S3 replay):** runs live S3 replay (100% full-epoch on planet
///   claims) only after the batch passes all cheap policy checks.
pub fn verify_contribution_batch(
    shard_dirs: &[PathBuf],
    replay_sample: usize,
    policy: &BatchPolicy,
) -> io::Result<ContributionBatchReport> {
    let required_min = policy.required_min_sectors();
    let mut batch_errors = Vec::new();
    let mut shard_reports = Vec::with_capacity(shard_dirs.len());
    let mut seen_sectors = BTreeSet::<String>::new();
    let mut seen_snapshots = BTreeMap::<String, String>::new();
    let mut seen_catalogs = BTreeMap::<String, String>::new();
    let mut seen_physical = BTreeMap::<(String, String, String), String>::new();
    let mut seen_input_sets = BTreeMap::<Vec<String>, String>::new();
    let mut total_bytes = 0u64;

    // Phase 1: cheap zero-network preflight & batch policy checks (0 S3 downloads!)
    for dir in shard_dirs {
        if policy.forbid_untrusted_receipts && dir.join("verification.json").exists() {
            batch_errors.push(format!(
                "Untrusted PR shard {} must not include verification.json (only post-merge CI on main may mint receipts)",
                dir.display()
            ));
        }

        let mut rep = verify_contribution_shard_inner(dir, 0, false)?;
        total_bytes += rep.total_bytes;

        if !seen_sectors.insert(rep.sector_id.clone()) {
            batch_errors.push(format!(
                "Duplicate sector '{}' submitted multiple times in the same PR batch",
                rep.sector_id
            ));
        }

        if let Ok(arc) = RomanArchive::open_existing(dir) {
            if let Ok(manifest) = arc.load_manifest() {
                if !manifest.snapshot_digest.is_empty() {
                    if let Some(prev_sec) = seen_snapshots
                        .insert(manifest.snapshot_digest.clone(), rep.sector_id.clone())
                    {
                        let msg = format!(
                            "Duplicate science snapshot '{}' submitted under both '{}' and '{}'",
                            manifest.snapshot_digest, prev_sec, rep.sector_id
                        );
                        rep.errors.push(msg.clone());
                        rep.passed = false;
                        rep.trust_tier = "rejected".to_string();
                        batch_errors.push(msg);
                    }
                }
                if !manifest.catalog_digest.is_empty() {
                    if let Some(prev_sec) =
                        seen_catalogs.insert(manifest.catalog_digest.clone(), rep.sector_id.clone())
                    {
                        let msg = format!(
                            "Duplicate master catalog '{}' submitted under both '{}' and '{}'",
                            manifest.catalog_digest, prev_sec, rep.sector_id
                        );
                        rep.errors.push(msg.clone());
                        rep.passed = false;
                        rep.trust_tier = "rejected".to_string();
                        batch_errors.push(msg);
                    }
                }
                let mut input_hashes: Vec<String> = manifest
                    .epochs
                    .iter()
                    .map(|e| e.input_sha256.clone())
                    .filter(|s| !s.is_empty())
                    .collect();
                input_hashes.sort();
                if !input_hashes.is_empty() {
                    if let Some(prev_sec) =
                        seen_input_sets.insert(input_hashes, rep.sector_id.clone())
                    {
                        let msg = format!(
                            "Duplicate exposure set submitted under both '{}' and '{}'",
                            prev_sec, rep.sector_id
                        );
                        rep.errors.push(msg.clone());
                        rep.passed = false;
                        rep.trust_tier = "rejected".to_string();
                        batch_errors.push(msg);
                    }
                }
                let det_key = manifest
                    .detector
                    .clone()
                    .unwrap_or_default()
                    .to_ascii_uppercase();
                let filt_key = manifest
                    .filter
                    .clone()
                    .unwrap_or_default()
                    .to_ascii_uppercase();
                if !manifest.master_obs_id.is_empty() {
                    let phys_key = (det_key, filt_key, manifest.master_obs_id.clone());
                    if let Some(prev_sec) = seen_physical.insert(phys_key, rep.sector_id.clone()) {
                        let msg = format!(
                            "Duplicate physical pointing (master '{}') submitted under both '{}' and '{}'",
                            manifest.master_obs_id, prev_sec, rep.sector_id
                        );
                        rep.errors.push(msg.clone());
                        rep.passed = false;
                        rep.trust_tier = "rejected".to_string();
                        batch_errors.push(msg);
                    }
                }

                let accepted_epochs = manifest
                    .epochs
                    .iter()
                    .filter(|e| e.alignment_accepted)
                    .count();
                if accepted_epochs < policy.min_epochs_per_sector {
                    let msg = format!(
                        "Sector '{}' has only {} aligned epochs (minimum required per sector: {})",
                        rep.sector_id, accepted_epochs, policy.min_epochs_per_sector
                    );
                    rep.errors.push(msg.clone());
                    rep.passed = false;
                    rep.trust_tier = "rejected".to_string();
                    batch_errors.push(msg);
                }
            }
        }
        shard_reports.push(rep);
    }

    if seen_sectors.len() < required_min {
        batch_errors.push(format!(
            "Batch too small: {} unique sector(s) submitted, minimum required is {} (policy: min_sectors={}, min_open_fraction={:.0}%, open_sectors={:?})",
            seen_sectors.len(),
            required_min,
            policy.min_sectors,
            policy.min_open_fraction * 100.0,
            policy.open_sectors
        ));
    }

    let preflight_ok = batch_errors.is_empty()
        && !shard_reports.is_empty()
        && shard_reports.iter().all(|r| r.passed);

    // Phase 2: run STScI S3 replay ONLY when replay_sample > 0 AND all batch policy & structural checks pass!
    if preflight_ok && replay_sample > 0 {
        for (idx, dir) in shard_dirs.iter().enumerate() {
            let target_replay = if shard_reports[idx].full_replay_required {
                RomanArchive::open_existing(dir)
                    .and_then(|a| a.load_manifest())
                    .map(|m| m.epochs.len())
                    .unwrap_or(replay_sample.max(1))
            } else {
                replay_sample
            };
            if target_replay == 0 {
                continue;
            }
            let arc = RomanArchive::open_existing(dir)?;
            match verify_archive_with_replay(&arc, target_replay) {
                Ok(rep) => {
                    let exact_all = !rep.replays.is_empty()
                        && rep.replays.iter().all(|r| r.exact_payload_match);
                    let full_req = shard_reports[idx].full_replay_required;
                    let ok_replay = rep.replay_passed && (!full_req || exact_all);
                    shard_reports[idx].epochs_replayed = rep.epochs_replayed;
                    shard_reports[idx].replay_passed = ok_replay;
                    if !rep.replay_passed {
                        shard_reports[idx].errors.push(format!(
                            "STScI S3 deterministic replay failed ({} epochs replayed)",
                            rep.epochs_replayed
                        ));
                    } else if full_req && !exact_all {
                        shard_reports[idx].errors.push(
                            "Planet-claim full-epoch replay requires bit-exact payload parity on every epoch"
                                .to_string(),
                        );
                    }
                    shard_reports[idx].passed = shard_reports[idx].errors.is_empty() && ok_replay;
                    let manifest_epochs = arc.load_manifest().map(|m| m.epochs.len()).unwrap_or(0);
                    shard_reports[idx].trust_tier = if shard_reports[idx].passed
                        && full_req
                        && exact_all
                        && rep.epochs_replayed == manifest_epochs
                    {
                        "full_replay_verified"
                    } else if shard_reports[idx].passed && rep.epochs_replayed > 0 {
                        "ci_replay_verified"
                    } else {
                        "rejected"
                    }
                    .to_string();
                }
                Err(e) => {
                    shard_reports[idx].replay_passed = false;
                    shard_reports[idx].passed = false;
                    shard_reports[idx].trust_tier = "rejected".to_string();
                    shard_reports[idx]
                        .errors
                        .push(format!("STScI S3 replay error: {e}"));
                }
            }
            let _ = cleanup_archive_scratch(dir);
        }
    } else {
        for dir in shard_dirs {
            let _ = cleanup_archive_scratch(dir);
        }
    }

    let all_shards_ok = !shard_reports.is_empty() && shard_reports.iter().all(|r| r.passed);
    let passed = batch_errors.is_empty() && all_shards_ok;

    Ok(ContributionBatchReport {
        passed,
        shards_submitted: shard_dirs.len(),
        unique_sectors: seen_sectors.len(),
        required_min_sectors: required_min,
        min_epochs_per_sector: policy.min_epochs_per_sector,
        total_bytes,
        batch_errors,
        shard_reports,
    })
}

/// Re-runs offline planet/variability detection (`reanalyze_archive`) ONCE across every verified
/// `RCE3` archive with ZERO NASA downloads, sweeps scratch temp files, and rebuilds
/// `inventory/community_inventory.json` stamped with the latest `DETECTION_ALGORITHM_VERSION`.
pub fn reanalyze_inventory_shards(
    scan_dirs: &[PathBuf],
    out_path: &Path,
) -> io::Result<ReanalyzeInventoryReport> {
    let t0 = std::time::Instant::now();
    let canonical_profile = ExtractionProfile::default();
    let (inventory, shards_reanalyzed, scratch_bytes_freed) =
        build_community_inventory_inner(scan_dirs, out_path, true, true)?;
    Ok(ReanalyzeInventoryReport {
        detection_version: DETECTION_ALGORITHM_VERSION.to_string(),
        profile_version: canonical_profile.algorithm_version,
        shards_reanalyzed,
        scratch_bytes_freed,
        elapsed_sec: (t0.elapsed().as_secs_f64() * 100.0).round() / 100.0,
        inventory,
    })
}

fn region_meta_for_sector(
    sector_id: &str,
) -> (&'static str, &'static str, Option<u32>, Option<u32>) {
    if sector_id.starts_with("lmc") {
        ("lmc", "Large Magellanic Cloud", Some(15), Some(16))
    } else {
        (
            "milky-way-heart",
            "The heart of the Milky Way",
            Some(10),
            Some(17),
        )
    }
}

/// Builds the canonical `inventory/community_inventory.json` index from verified sectors
/// (scanning both `contributions/` and optional canonical baseline archive directories).
pub fn build_community_inventory(
    scan_dirs: &[PathBuf],
    out_path: &Path,
) -> io::Result<CommunityInventory> {
    let (inv, _, _) = build_community_inventory_inner(scan_dirs, out_path, false, false)?;
    Ok(inv)
}

fn build_community_inventory_inner(
    scan_dirs: &[PathBuf],
    out_path: &Path,
    sweep_scratch: bool,
    fail_on_skipped: bool,
) -> io::Result<(CommunityInventory, usize, u64)> {
    let canonical_profile = ExtractionProfile::default();
    let canonical_digest = canonical_profile.digest();

    let mut sectors_by_key: BTreeMap<String, InventorySector> = BTreeMap::new();
    let mut discoveries_by_id: BTreeMap<String, InventoryDiscovery> = BTreeMap::new();
    let mut movers_by_id: BTreeMap<String, InventoryMover> = BTreeMap::new();
    let mut mover_sky_pts_by_id: BTreeMap<String, Vec<(f64, f64, f64)>> = BTreeMap::new();
    let mut transients_by_id: BTreeMap<String, InventoryTransient> = BTreeMap::new();
    let mut all_contributors: BTreeSet<String> = BTreeSet::new();
    let mut skipped_shards: Vec<SkippedShard> = Vec::new();
    let mut snapshot_contributors_by_sector: BTreeMap<(String, String), BTreeSet<String>> =
        BTreeMap::new();
    let mut transient_winner_by_sector: BTreeMap<String, String> = BTreeMap::new();
    let mut stellar_winner_transient_epochs_by_sector: BTreeMap<String, usize> = BTreeMap::new();
    let mut shards_reanalyzed = 0usize;
    let mut scratch_bytes_freed = 0u64;

    // Recursively discover directories containing `manifest.json`
    let mut archive_dirs: Vec<PathBuf> = Vec::new();
    for root in scan_dirs {
        if !root.exists() {
            continue;
        }
        let mut stack = vec![root.clone()];
        while let Some(d) = stack.pop() {
            if d.join("manifest.json").exists() {
                archive_dirs.push(d);
                continue;
            }
            if let Ok(rd) = fs::read_dir(&d) {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        stack.push(p);
                    }
                }
            }
        }
    }
    archive_dirs.sort();

    for arc_dir in archive_dirs {
        let rel_display = arc_dir
            .strip_prefix(std::env::current_dir().unwrap_or_default())
            .unwrap_or(&arc_dir)
            .display()
            .to_string();
        if sweep_scratch {
            scratch_bytes_freed += cleanup_archive_scratch(&arc_dir).unwrap_or(0);
        }
        let is_thin = crate::blob::is_thin_shard(&arc_dir);
        let work_dir = if is_thin {
            match crate::blob::hydrate_shard_to_cache(&arc_dir, Path::new("out/blob_cache"), true) {
                Ok(cached) => cached,
                Err(e) => {
                    skipped_shards.push(SkippedShard {
                        path: rel_display,
                        reason: format!("Failed to hydrate GitHub Release blob: {e}"),
                    });
                    continue;
                }
            }
        } else {
            arc_dir.clone()
        };
        let arc = match RomanArchive::open_existing(&work_dir) {
            Ok(a) => a,
            Err(e) => {
                skipped_shards.push(SkippedShard {
                    path: rel_display,
                    reason: format!("Failed to open archive: {e}"),
                });
                continue;
            }
        };
        let val = match arc.validate() {
            Ok(v) => v,
            Err(e) => {
                skipped_shards.push(SkippedShard {
                    path: rel_display,
                    reason: format!("Validation error: {e}"),
                });
                continue;
            }
        };
        if !val.valid {
            skipped_shards.push(SkippedShard {
                path: rel_display,
                reason: format!("Invalid archive: {}", val.errors.join("; ")),
            });
            continue;
        }
        let manifest = match arc.load_manifest() {
            Ok(m) => m,
            Err(e) => {
                skipped_shards.push(SkippedShard {
                    path: rel_display,
                    reason: format!("Manifest error: {e}"),
                });
                continue;
            }
        };
        let expected_shard_digest =
            ExtractionProfile::for_manifest_profile(&manifest.extraction_profile).digest();
        if manifest.profile_digest != expected_shard_digest
            || !ExtractionProfile::is_accepted_canonical_digest(&manifest.profile_digest)
        {
            skipped_shards.push(SkippedShard {
                path: rel_display,
                reason: format!(
                    "Non-canonical profile_digest {} (expected {})",
                    manifest.profile_digest, expected_shard_digest
                ),
            });
            continue;
        }
        // ZERO-TRUST INVENTORY GATE: Only include archives carrying a valid snapshot-bound
        // `verification.json` receipt produced by live STScI S3 replay! Unverified exports
        // are NEVER published as verified!
        let Some(receipt) = fs::read(arc_dir.join("verification.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<VerificationReceipt>(&b).ok())
            .filter(|r| {
                r.replay_passed
                    && r.epochs_replayed > 0
                    && r.profile_digest == manifest.profile_digest
                    && !r.catalog_digest.is_empty()
                    && r.catalog_digest == manifest.catalog_digest
                    && !r.snapshot_digest.is_empty()
                    && r.snapshot_digest == manifest.snapshot_digest
            })
        else {
            skipped_shards.push(SkippedShard {
                path: rel_display,
                reason: "Missing or stale snapshot-bound verification.json receipt".to_string(),
            });
            continue;
        };

        // Independently regenerate Proof Packets ONCE via offline `reanalyze_archive` instead of
        // blindly trusting contributor-submitted `proof_packets.json`!
        let re_cfg = ReanalyzeConfig {
            aperture: ApertureChoice::R25,
            ..Default::default()
        };
        let packets = match reanalyze_archive(&arc, &re_cfg) {
            Ok((_sum, pkts)) => {
                shards_reanalyzed += 1;
                if is_thin {
                    // Persist refreshed analysis summaries back into the thin shard in Git,
                    // and remove stale transient reports if the channel is no longer present!
                    let dst_ana = arc_dir.join("analysis");
                    let _ = fs::create_dir_all(&dst_ana);
                    for f in [
                        "proof_packets.json",
                        "movers.json",
                        "movers.ades.psv",
                        "new_sources.json",
                    ] {
                        let src_f = work_dir.join("analysis").join(f);
                        let dst_f = dst_ana.join(f);
                        if let Ok(bytes) = fs::read(&src_f) {
                            let _ = fs::write(&dst_f, bytes);
                        } else if f != "proof_packets.json" && dst_f.exists() {
                            let _ = fs::remove_file(&dst_f);
                        }
                    }
                }
                pkts
            }
            Err(e) => {
                skipped_shards.push(SkippedShard {
                    path: rel_display,
                    reason: format!("Offline reanalysis failed: {e}"),
                });
                continue;
            }
        };

        let contrib_meta: Option<ContributionMetadata> =
            fs::read(arc_dir.join("contribution.json"))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok());

        let fallback_name = arc_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("sector")
            .to_string();
        let sector_id = contrib_meta
            .as_ref()
            .map(|c| c.sector_id.clone())
            .unwrap_or(fallback_name);
        let (def_reg, def_reg_name, def_gx, def_gy) = region_meta_for_sector(&sector_id);
        let region_id = contrib_meta
            .as_ref()
            .map(|c| c.region_id.clone())
            .unwrap_or_else(|| def_reg.to_string());
        let region_name = if region_id == "lmc" {
            "Large Magellanic Cloud"
        } else {
            def_reg_name
        }
        .to_string();
        let tile_gx = contrib_meta.as_ref().and_then(|c| c.tile_gx).or(def_gx);
        let tile_gy = contrib_meta.as_ref().and_then(|c| c.tile_gy).or(def_gy);
        let contributor = contrib_meta
            .as_ref()
            .map(|c| c.contributor.clone())
            .unwrap_or_else(|| receipt.contributor.clone());
        all_contributors.insert(contributor.clone());

        let accepted_epochs_count = manifest
            .epochs
            .iter()
            .filter(|e| e.alignment_accepted)
            .count();
        let verified_transient_epochs = if manifest.transients_archived {
            manifest
                .epochs
                .iter()
                .filter(|e| e.alignment_accepted && e.transient_file.is_some())
                .count()
        } else {
            0
        };
        let entry = sectors_by_key
            .entry(sector_id.clone())
            .or_insert_with(|| InventorySector {
                sector_id: sector_id.clone(),
                region_id: region_id.clone(),
                region_name: region_name.clone(),
                tile_gx,
                tile_gy,
                filter: manifest.filter.clone(),
                detector: manifest.detector.clone(),
                ra_v1: manifest.ra_v1,
                dec_v1: manifest.dec_v1,
                epochs_count: accepted_epochs_count,
                transient_epochs_count: verified_transient_epochs,
                master_stars_count: manifest.master_stars_count,
                time_span_hours: manifest.time_span_hours(),
                profile_digest: manifest.profile_digest.clone(),
                catalog_digest: manifest.catalog_digest.clone(),
                snapshot_digest: manifest.snapshot_digest.clone(),
                detection_version: DETECTION_ALGORITHM_VERSION.to_string(),
                trust_tier: receipt.trust_tier.clone(),
                contributors: Vec::new(),
                shard_path: rel_display.clone(),
                p1_active_candidates: 0,
                p2_unexplained_signals: 0,
                p3_ruled_out_signals: 0,
            });
        let is_new_entry = entry.contributors.is_empty();
        let same_verified_snapshot = entry.snapshot_digest == manifest.snapshot_digest;
        let snap_key = (sector_id.clone(), manifest.snapshot_digest.clone());
        let snap_set = snapshot_contributors_by_sector.entry(snap_key).or_default();
        snap_set.insert(contributor.clone());
        let consensus_count = snap_set.len();

        // Independent per-channel ownership:
        // 1. Stellar photometry & discoveries: won by the deepest `accepted_epochs_count`
        //    (breaking equal-depth ties in favor of more verified `RCTD1` transient epochs).
        // 2. Transient (`RCTD1`) movers & new sources: won independently by the shard with the
        //    most verified `RCTD1` transient epochs — so adding asteroid/supernova coverage to an
        //    older pre-`RCTD1` 35-ep sector still publishes verified movers/supernovae (attributed
        //    to the contributor who found them!) without leaking stale shallower stellar candidates.
        let prev_stellar_tr_ep = stellar_winner_transient_epochs_by_sector
            .get(&sector_id)
            .copied()
            .unwrap_or(0);
        let stellar_replaces = !is_new_entry
            && !same_verified_snapshot
            && (accepted_epochs_count > entry.epochs_count
                || (accepted_epochs_count == entry.epochs_count
                    && verified_transient_epochs > prev_stellar_tr_ep));
        let shard_wins_stellar = if is_new_entry {
            entry.contributors.push(contributor.clone());
            stellar_winner_transient_epochs_by_sector
                .insert(sector_id.clone(), verified_transient_epochs);
            true
        } else if stellar_replaces {
            // Atomically replace the winning stellar shard AND prune stale stellar discoveries
            // from the superseded shard (transient channels are owned independently below!).
            let prev_transient_winner_contrib =
                if entry.transient_epochs_count > verified_transient_epochs {
                    transient_winner_by_sector.get(&sector_id).cloned()
                } else {
                    None
                };
            entry.ra_v1 = manifest.ra_v1;
            entry.dec_v1 = manifest.dec_v1;
            entry.epochs_count = accepted_epochs_count;
            entry.master_stars_count = manifest.master_stars_count;
            entry.time_span_hours = manifest.time_span_hours();
            entry.profile_digest = manifest.profile_digest.clone();
            entry.catalog_digest = manifest.catalog_digest.clone();
            entry.snapshot_digest = manifest.snapshot_digest.clone();
            entry.trust_tier = if consensus_count >= 2 {
                "consensus_verified".to_string()
            } else {
                receipt.trust_tier.clone()
            };
            entry.shard_path = rel_display.clone();
            entry.contributors = vec![contributor.clone()];
            if let Some(prev_c) = prev_transient_winner_contrib {
                if !entry.contributors.contains(&prev_c) {
                    entry.contributors.push(prev_c);
                }
            }
            stellar_winner_transient_epochs_by_sector
                .insert(sector_id.clone(), verified_transient_epochs);
            entry.p1_active_candidates = 0;
            entry.p2_unexplained_signals = 0;
            entry.p3_ruled_out_signals = 0;
            discoveries_by_id
                .retain(|_, d| !(d.region_id == region_id && d.sector_id == sector_id));
            true
        } else if same_verified_snapshot {
            if !entry.contributors.contains(&contributor) {
                entry.contributors.push(contributor.clone());
            }
            if consensus_count >= 2 {
                entry.trust_tier = "consensus_verified".to_string();
                for d in discoveries_by_id.values_mut() {
                    if d.region_id == region_id && d.sector_id == sector_id {
                        d.trust_tier = entry.trust_tier.clone();
                    }
                }
            }
            true
        } else {
            // Losing shallower or superseded stellar shard: NEVER leak its stellar candidates!
            false
        };

        let shard_wins_transients = verified_transient_epochs > 0
            && (is_new_entry
                || verified_transient_epochs > entry.transient_epochs_count
                || (same_verified_snapshot
                    && verified_transient_epochs == entry.transient_epochs_count));
        if shard_wins_transients {
            if !is_new_entry && verified_transient_epochs > entry.transient_epochs_count {
                movers_by_id.retain(|_, m| !(m.region_id == region_id && m.sector_id == sector_id));
                mover_sky_pts_by_id.retain(|id, _| movers_by_id.contains_key(id));
                transients_by_id
                    .retain(|_, t| !(t.region_id == region_id && t.sector_id == sector_id));
                entry.transient_epochs_count = verified_transient_epochs;
                let prev_tw =
                    transient_winner_by_sector.insert(sector_id.clone(), contributor.clone());
                if let Some(prev_c) = prev_tw {
                    if prev_c != contributor {
                        let still_stellar_owner = snapshot_contributors_by_sector
                            .get(&(sector_id.clone(), entry.snapshot_digest.clone()))
                            .is_some_and(|set| set.contains(&prev_c));
                        if !still_stellar_owner {
                            entry.contributors.retain(|c| c != &prev_c);
                        }
                    }
                }
            } else if is_new_entry {
                transient_winner_by_sector.insert(sector_id.clone(), contributor.clone());
            }
            if !entry.contributors.contains(&contributor) {
                entry.contributors.push(contributor.clone());
            }
        }

        if !shard_wins_stellar && !shard_wins_transients {
            continue;
        }

        let tns_csv_path = Path::new("out/tns_public.csv");
        let tns_cache_available = tns_csv_path.exists();

        if shard_wins_stellar {
            let reg: Option<CandidateRegistry> =
                fs::read(arc_dir.join("analysis").join("candidate_registry.json"))
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok())
                    .filter(|r: &CandidateRegistry| {
                        !r.catalog_digest.is_empty()
                            && r.catalog_digest == manifest.catalog_digest
                            && (r.snapshot_digest.is_empty()
                                || r.snapshot_digest == manifest.snapshot_digest)
                    });
            let reg_snapshot_fresh = reg.as_ref().is_some_and(|r| {
                !r.snapshot_digest.is_empty() && r.snapshot_digest == manifest.snapshot_digest
            });
            let (p1_cnt, p2_cnt, p3_cnt) = classify_sector_priority_counts(&packets, reg.as_ref());
            entry.p1_active_candidates = entry.p1_active_candidates.max(p1_cnt);
            entry.p2_unexplained_signals = entry.p2_unexplained_signals.max(p2_cnt);
            entry.p3_ruled_out_signals = entry.p3_ruled_out_signals.max(p3_cnt);
            let reg_map: BTreeMap<usize, &_> = reg
                .as_ref()
                .map(|r| r.entries.iter().map(|e| (e.star_id, e)).collect())
                .unwrap_or_default();

            let reg_checked_ok = reg.as_ref().is_some_and(|r| {
                r.gaia_checked && r.vsx_checked && r.catalog_errors == 0 && reg_snapshot_fresh
            });
            let reg_has_err = reg.as_ref().is_some_and(|r| r.catalog_errors > 0);

            for p in packets {
                let re = reg_map.get(&p.star_id).copied();
                let vsx_name = re
                    .and_then(|e| e.vsx.as_ref())
                    .filter(|v| v.sep_arcsec <= 1.5)
                    .map(|v| v.name.clone());
                let gaia_var = re.and_then(|e| e.gaia_dr3.as_ref()).is_some_and(|g| {
                    g.sep_arcsec <= 0.5
                        && g.phot_variable_flag
                            .as_deref()
                            .is_some_and(|f| f.eq_ignore_ascii_case("VARIABLE"))
                });
                let is_known_exo = re
                    .and_then(|e| e.confirmed_exoplanet.as_ref())
                    .is_some_and(|ex| ex.sep_arcsec <= 2.0);
                let is_known = vsx_name.is_some() || gaia_var;
                let (grp, badge) = match (p.discovery_group, p.evidence_badge) {
                    (Some(g), Some(b)) => (g, b),
                    _ => crate::timeseries::classify_7group_signal(
                        &p.planet_analysis,
                        &p.classification,
                        &p.vetting_status,
                        p.amplitude_mag,
                        p.max_dip_sigma,
                        p.max_spike_sigma,
                        p.von_neumann_eta,
                        p.var_chi2_red,
                    ),
                };
                let is_vetted_pass = p.vetting_status == "PASS";
                let is_blended_eb = p.vetting_status == "BLENDED_BINARY";
                let is_planet = is_vetted_pass
                    && !is_known
                    && matches!(
                        p.classification.as_str(),
                        "transit_candidate" | "microlensing_planet_candidate"
                    );
                let is_single_lens =
                    is_vetted_pass && !is_known && p.classification == "microlensing_candidate";
                // Exclude hard-vetoed (`VETOED`) and `INSUFFICIENT` packets so proven instrumental
                // artifacts NEVER leak into HIGH, MEDIUM, or LOW inventory watchlists!
                if p.confidence.as_deref().is_some_and(|c| {
                    c.eq_ignore_ascii_case("VETOED") || c.eq_ignore_ascii_case("INSUFFICIENT")
                }) {
                    continue;
                }
                if p.classification == "quiet_star" && !is_known {
                    continue;
                }
                if !is_vetted_pass && !is_blended_eb {
                    continue;
                }
                let tier = if is_known_exo && is_vetted_pass {
                    "confirmed_planet"
                } else if is_planet {
                    "planet_candidate"
                } else if is_single_lens {
                    "microlensing_candidate"
                } else if is_known {
                    "known_system_redetected"
                } else if is_blended_eb || grp == crate::planet::DiscoveryGroup::EclipsingBinary {
                    "eclipsing_binary"
                } else if grp == crate::planet::DiscoveryGroup::ExplosionTransient {
                    "explosion_transient"
                } else if grp == crate::planet::DiscoveryGroup::StellarFlare {
                    "stellar_flare"
                } else if grp == crate::planet::DiscoveryGroup::PulsatingRotatingVariable {
                    "variable_star"
                } else {
                    "unexplained_signal"
                };
                let (tns_hit, tns_err) = if grp == crate::planet::DiscoveryGroup::ExplosionTransient
                    && tns_cache_available
                {
                    if let (Some(ra), Some(dec)) = (p.ra_deg, p.dec_deg) {
                        match crate::registry::query_tns_cache(ra, dec, 2.5, tns_csv_path) {
                            Ok(hit) => (hit, false),
                            Err(_) => (None, true),
                        }
                    } else {
                        (None, false)
                    }
                } else {
                    (None, false)
                };
                // Strict novelty honesty: require an ACTUAL fresh registry entry (`re.is_some()`)
                // covering THIS star before certifying `NOVEL_CANDIDATE`!
                let star_catalog_checked = re.is_some() && reg_checked_ok && !tns_err;
                let novelty = crate::registry::map_entry_novelty_status(
                    is_known_exo && is_vetted_pass,
                    false,
                    tns_hit.is_some(),
                    is_known,
                    reg_has_err || tns_err,
                    !star_catalog_checked,
                    is_vetted_pass,
                );
                let cand_id = re
                    .map(|e| e.candidate_id.clone())
                    .unwrap_or_else(|| format!("Star #{}", p.star_id));
                let name = tns_hit
                    .map(|t| t.name)
                    .or(vsx_name)
                    .or_else(|| {
                        re.and_then(|e| e.gaia_dr3.as_ref())
                            .map(|g| format!("Gaia DR3 {}", g.source_id))
                    })
                    .unwrap_or_else(|| cand_id.clone());
                let dq_clean_count = p.light_curve.iter().filter(|pt| pt.dq_clean).count();
                let valid_ep = p.planet_analysis.valid_epochs_used;
                let clean_epochs = if valid_ep > 0 {
                    valid_ep.min(dq_clean_count)
                } else {
                    dq_clean_count
                };
                // Single authoritative Rust observational confidence (NEVER inflated by catalog
                // novelty or consensus provenance!).
                let confidence = match p
                    .confidence
                    .as_deref()
                    .and_then(crate::confidence::Confidence::parse)
                {
                    Some(c) => c.as_str().to_string(),
                    None => {
                        if clean_epochs < crate::confidence::STELLAR_HIGH_MEDIUM_MIN_EPOCHS {
                            "LOW".to_string()
                        } else if p.vetting_status == "PASS" {
                            "HIGH".to_string()
                        } else {
                            "LOW".to_string()
                        }
                    }
                };
                let id = format!("{region_id}:{sector_id}:{}", p.star_id);
                discoveries_by_id.insert(
                    id.clone(),
                    InventoryDiscovery {
                        id,
                        sector_id: sector_id.clone(),
                        region_id: region_id.clone(),
                        star_id: p.star_id,
                        name,
                        candidate_id: cand_id,
                        classification: p.classification,
                        tier: tier.to_string(),
                        discovery_group: Some(grp.as_str().to_string()),
                        evidence_badge: Some(badge.as_str().to_string()),
                        novelty_status: Some(novelty.as_str().to_string()),
                        confidence: Some(confidence),
                        confidence_reasons: p.confidence_reasons,
                        confidence_policy_version: p.confidence_policy_version,
                        ra_deg: p.ra_deg.unwrap_or(0.0),
                        dec_deg: p.dec_deg.unwrap_or(0.0),
                        median_ab_mag: p.median_ab_mag,
                        epoch_count: clean_epochs,
                        trust_tier: entry.trust_tier.clone(),
                        contributor: contributor.clone(),
                    },
                );
            }
        } // end if shard_wins_stellar

        // ZERO-TRUST TRANSIENT GATE: Load movers & new-source transients STRICTLY from freshly
        // reanalyzed `work_dir/analysis/` AND ONLY when this shard owns the verified `RCTD1` channel!
        if shard_wins_transients
            && manifest.transients_archived
            && verified_transient_epochs >= crate::transients::MIN_MOVER_LINK_EPOCHS
        {
            let movers_src = work_dir.join("analysis").join("movers.json");
            if let Ok(bytes) = fs::read(&movers_src) {
                if let Ok(rep) =
                    serde_json::from_slice::<crate::cutout::MovingObjectSearchReport>(&bytes)
                {
                    for tr in rep.tracks {
                        let mid = format!("{region_id}:{sector_id}:mover:{}", tr.track_id);
                        let start_ra = tr.points.first().map(|p| p.ra_deg).unwrap_or(tr.mid_ra_deg);
                        let start_dec = tr
                            .points
                            .first()
                            .map(|p| p.dec_deg)
                            .unwrap_or(tr.mid_dec_deg);
                        let end_ra = tr.points.last().map(|p| p.ra_deg).unwrap_or(tr.mid_ra_deg);
                        let end_dec = tr
                            .points
                            .last()
                            .map(|p| p.dec_deg)
                            .unwrap_or(tr.mid_dec_deg);
                        let (regime, threat) = crate::transients::classify_mover_regime_and_threat(
                            tr.speed_arcsec_per_hour,
                        );
                        let sky_pts: Vec<(f64, f64, f64)> = tr
                            .points
                            .iter()
                            .filter_map(|pt| {
                                let t_sec = crate::cutout::parse_iso_seconds(&pt.start_time)?;
                                if pt.ra_deg.is_finite()
                                    && pt.dec_deg.is_finite()
                                    && (pt.ra_deg != 0.0 || pt.dec_deg != 0.0)
                                {
                                    Some((t_sec, pt.ra_deg, pt.dec_deg))
                                } else {
                                    None
                                }
                            })
                            .collect();
                        let (mover_conf, mover_reasons, mover_pv) = match tr
                            .confidence
                            .as_deref()
                            .and_then(crate::confidence::Confidence::parse)
                        {
                            Some(c) => (
                                c.as_str().to_string(),
                                tr.confidence_reasons.clone(),
                                tr.confidence_policy_version
                                    .unwrap_or(crate::confidence::CONFIDENCE_POLICY_VERSION),
                            ),
                            None => {
                                let dec = crate::confidence::evaluate_mover_confidence(
                                    tr.matched_frames,
                                    tr.has_wcs.unwrap_or(sky_pts.len() >= 2),
                                    tr.linear_rms_px,
                                    tr.total_displacement_px,
                                    tr.median_snr,
                                    tr.clean_stamp_count.unwrap_or(0),
                                );
                                (
                                    dec.confidence_label().to_string(),
                                    dec.reason_strings(),
                                    dec.policy_version,
                                )
                            }
                        };
                        if mover_conf == "VETOED" || mover_conf == "INSUFFICIENT" {
                            continue;
                        }
                        if sky_pts.len() >= 2 {
                            mover_sky_pts_by_id.insert(mid.clone(), sky_pts);
                        }
                        movers_by_id.insert(
                            mid.clone(),
                            InventoryMover {
                                id: mid,
                                sector_id: sector_id.clone(),
                                region_id: region_id.clone(),
                                track_id: tr.track_id,
                                detector: rep.detector.clone(),
                                detections: tr.matched_frames,
                                speed_arcsec_hr: tr.speed_arcsec_per_hour,
                                total_disp_arcsec: tr.total_displacement_arcsec,
                                linear_rms_arcsec: (tr.linear_rms_px * 0.11 * 1000.0).round()
                                    / 1000.0,
                                median_snr: tr.median_snr as f32,
                                start_ra_deg: start_ra,
                                start_dec_deg: start_dec,
                                end_ra_deg: end_ra,
                                end_dec_deg: end_dec,
                                discovery_group: crate::planet::DiscoveryGroup::SolarSystemMover
                                    .as_str()
                                    .to_string(),
                                evidence_badge: crate::planet::EvidenceBadge::MovingTrackAdes
                                    .as_str()
                                    .to_string(),
                                // Honest novelty: movers have not yet been queried against JPL Horizons (-211) offline!
                                novelty_status:
                                    crate::planet::NoveltyStatus::UnverifiedCatalogSkipped
                                        .as_str()
                                        .to_string(),
                                confidence: Some(mover_conf),
                                confidence_reasons: mover_reasons,
                                confidence_policy_version: Some(mover_pv),
                                orbital_regime: Some(regime.to_string()),
                                threat_class: Some(threat.to_string()),
                                linked_sectors: Vec::new(),
                                linked_detectors: Vec::new(),
                                linked_contributors: Vec::new(),
                                contributor: contributor.clone(),
                            },
                        );
                    }
                }
            }
        }

        if shard_wins_transients
            && manifest.transients_archived
            && verified_transient_epochs >= crate::transients::MIN_NEW_SOURCE_EPOCHS
        {
            let trans_src = work_dir.join("analysis").join("new_sources.json");
            if let Ok(bytes) = fs::read(&trans_src) {
                if let Ok(rep) =
                    serde_json::from_slice::<crate::transients::NewSourceSearchReport>(&bytes)
                {
                    for cand in rep.transients {
                        let novelty = if cand.has_wcs && tns_cache_available {
                            match crate::registry::query_tns_cache(
                                cand.ra_deg,
                                cand.dec_deg,
                                2.5,
                                tns_csv_path,
                            ) {
                                Ok(Some(_)) => crate::planet::NoveltyStatus::KnownTnsTransient,
                                Ok(None) => crate::planet::NoveltyStatus::NovelCandidate,
                                Err(_) => crate::planet::NoveltyStatus::UnverifiedCatalogError,
                            }
                        } else {
                            crate::planet::NoveltyStatus::UnverifiedCatalogSkipped
                        };
                        let (tr_conf, tr_reasons, tr_pv) = match cand
                            .confidence
                            .as_deref()
                            .and_then(crate::confidence::Confidence::parse)
                        {
                            Some(c) => (
                                c.as_str().to_string(),
                                cand.confidence_reasons.clone(),
                                cand.confidence_policy_version
                                    .unwrap_or(crate::confidence::CONFIDENCE_POLICY_VERSION),
                            ),
                            None => {
                                let dec = crate::confidence::evaluate_new_source_confidence(
                                    cand.matched_epochs,
                                    cand.distinct_det_placements.unwrap_or(2),
                                    cand.has_wcs,
                                    cand.pos_std_px,
                                    cand.peak_snr,
                                    cand.clean_stamp_count
                                        .unwrap_or(usize::from(cand.stamp_9x9.len() == 81)),
                                    cand.ref_flux,
                                );
                                (
                                    dec.confidence_label().to_string(),
                                    dec.reason_strings(),
                                    dec.policy_version,
                                )
                            }
                        };
                        if tr_conf == "VETOED" || tr_conf == "INSUFFICIENT" {
                            continue;
                        }
                        let tid =
                            format!("{region_id}:{sector_id}:transient:{}", cand.transient_id);
                        transients_by_id.insert(
                            tid.clone(),
                            InventoryTransient {
                                id: tid,
                                sector_id: sector_id.clone(),
                                region_id: region_id.clone(),
                                transient_id: cand.transient_id,
                                detector: rep.detector.clone(),
                                ra_deg: cand.ra_deg,
                                dec_deg: cand.dec_deg,
                                peak_snr: cand.peak_snr as f32,
                                median_flux: cand.median_flux as f32,
                                n_detections: cand.matched_epochs,
                                near_extended_host: cand.near_extended_host,
                                is_new_source: cand.blank_sky,
                                discovery_group: cand.discovery_group,
                                evidence_badge: cand.evidence_badge,
                                novelty_status: novelty.as_str().to_string(),
                                confidence: Some(tr_conf),
                                confidence_reasons: tr_reasons,
                                confidence_policy_version: Some(tr_pv),
                                contributor: contributor.clone(),
                            },
                        );
                    }
                }
            }
        }
    }

    let sectors: Vec<InventorySector> = sectors_by_key.into_values().collect();
    let discoveries: Vec<InventoryDiscovery> = discoveries_by_id.into_values().collect();
    let movers: Vec<InventoryMover> =
        coalesce_cross_detector_movers(movers_by_id, &mover_sky_pts_by_id);
    let transients: Vec<InventoryTransient> = transients_by_id.into_values().collect();
    let mut group_counts_high: BTreeMap<String, usize> = BTreeMap::new();
    let mut group_counts_medium: BTreeMap<String, usize> = BTreeMap::new();
    let mut group_counts_low: BTreeMap<String, usize> = BTreeMap::new();
    let mut total_medium_confidence = 0usize;
    let mut total_low_confidence = 0usize;

    let tally_group = |conf: Option<&str>,
                       grp: String,
                       g_hi: &mut BTreeMap<String, usize>,
                       g_med: &mut BTreeMap<String, usize>,
                       g_lo: &mut BTreeMap<String, usize>,
                       n_med: &mut usize,
                       n_lo: &mut usize| {
        match conf.and_then(crate::confidence::Confidence::parse) {
            Some(crate::confidence::Confidence::High) => {
                *g_hi.entry(grp).or_insert(0) += 1;
            }
            Some(crate::confidence::Confidence::Medium) => {
                *g_med.entry(grp).or_insert(0) += 1;
                *n_med += 1;
            }
            _ => {
                *g_lo.entry(grp).or_insert(0) += 1;
                *n_lo += 1;
            }
        }
    };

    for d in &discoveries {
        let g = d
            .discovery_group
            .clone()
            .unwrap_or_else(|| "unexplained_signal".to_string());
        tally_group(
            d.confidence.as_deref(),
            g,
            &mut group_counts_high,
            &mut group_counts_medium,
            &mut group_counts_low,
            &mut total_medium_confidence,
            &mut total_low_confidence,
        );
    }
    for m in &movers {
        tally_group(
            m.confidence.as_deref(),
            m.discovery_group.clone(),
            &mut group_counts_high,
            &mut group_counts_medium,
            &mut group_counts_low,
            &mut total_medium_confidence,
            &mut total_low_confidence,
        );
    }
    for t in &transients {
        tally_group(
            t.confidence.as_deref(),
            t.discovery_group.clone(),
            &mut group_counts_high,
            &mut group_counts_medium,
            &mut group_counts_low,
            &mut total_medium_confidence,
            &mut total_low_confidence,
        );
    }
    let group_counts = group_counts_high.clone();
    let total_epochs: usize = sectors.iter().map(|s| s.epochs_count).sum();
    let total_stars_tracked: usize = sectors.iter().map(|s| s.master_stars_count).sum();
    let total_planet_candidates = discoveries
        .iter()
        .filter(|d| {
            d.confidence
                .as_deref()
                .is_some_and(|c| c.eq_ignore_ascii_case("HIGH"))
                && (d.tier == "planet_candidate" || d.tier == "confirmed_planet")
        })
        .count();
    let total_known_systems = discoveries
        .iter()
        .filter(|d| d.tier == "known_system_redetected")
        .count();

    if fail_on_skipped && !skipped_shards.is_empty() {
        let details: Vec<String> = skipped_shards
            .iter()
            .map(|s| format!("{} ({})", s.path, s.reason))
            .collect();
        return Err(io::Error::other(format!(
            "Refusing to publish partial inventory: {} shard(s) skipped: {}",
            skipped_shards.len(),
            details.join("; ")
        )));
    }

    let v5_10k_digest =
        ExtractionProfile::for_options_v5(crate::archive::CANONICAL_MAX_STARS, false).digest();
    let v5_uncapped_digest =
        ExtractionProfile::for_options_v5(crate::archive::UNCAPPED_MAX_STARS, false).digest();
    let v5_dumo_digest =
        ExtractionProfile::for_options_v5(crate::archive::UNCAPPED_MAX_STARS, true).digest();
    let all_v5 = !sectors.is_empty()
        && sectors.iter().all(|s| {
            s.profile_digest == v5_10k_digest
                || s.profile_digest == v5_uncapped_digest
                || s.profile_digest == v5_dumo_digest
        });
    let (inv_profile_version, inv_profile_digest) = if all_v5 {
        let first_dig = sectors[0].profile_digest.clone();
        (crate::archive::PROFILE_VERSION_V5.to_string(), first_dig)
    } else {
        (canonical_profile.algorithm_version, canonical_digest)
    };

    let inv = CommunityInventory {
        schema_version: 2,
        repo: "kkollsga/roman-star-analyzer".to_string(),
        profile_version: inv_profile_version,
        profile_digest: inv_profile_digest,
        detection_version: DETECTION_ALGORITHM_VERSION.to_string(),
        updated_at: utc_iso_now(),
        total_sectors: sectors.len(),
        total_epochs,
        total_stars_tracked,
        total_planet_candidates,
        total_known_systems,
        total_medium_confidence,
        total_low_confidence,
        group_counts,
        group_counts_high,
        group_counts_medium,
        group_counts_low,
        contributors: all_contributors.into_iter().collect(),
        sectors,
        discoveries,
        movers,
        transients,
        skipped_shards,
    };

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(
        out_path,
        serde_json::to_vec_pretty(&inv).map_err(io::Error::other)?,
    )?;
    Ok((inv, shards_reanalyzed, scratch_bytes_freed))
}

/// Synchronizes the local cached `community_inventory.json` against GitHub using HTTP `ETag`
/// conditional GET so repeated checks cost ~0 bytes when nothing changed.
pub fn sync_community_inventory(
    source_url: &str,
    local_cache_path: &Path,
) -> io::Result<InventorySyncReport> {
    if !source_url.starts_with("https://") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Inventory sync URL must use https://",
        ));
    }
    let prev: Option<CommunityInventory> = fs::read(local_cache_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let prev_sectors: BTreeSet<String> = prev
        .as_ref()
        .map(|i| i.sectors.iter().map(|s| s.sector_id.clone()).collect())
        .unwrap_or_default();

    let etag_path = local_cache_path.with_extension("etag");
    let prev_etag = fs::read_to_string(&etag_path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let hdr_tmp = std::env::temp_dir().join(format!("roman_inv_{}.hdr", std::process::id()));
    let body_tmp = std::env::temp_dir().join(format!("roman_inv_{}.json", std::process::id()));

    let mut args = vec![
        "-sS".to_string(),
        "-L".to_string(),
        "--max-time".to_string(),
        "15".to_string(),
        "-D".to_string(),
        hdr_tmp.display().to_string(),
        "-o".to_string(),
        body_tmp.display().to_string(),
        "-w".to_string(),
        "%{http_code}".to_string(),
    ];
    if let Some(ref et) = prev_etag {
        args.push("-H".to_string());
        args.push(format!("If-None-Match: {et}"));
    }
    args.push(source_url.to_string());

    let out = Command::new("curl").args(&args).output()?;
    let status_code = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let hdr_text = fs::read_to_string(&hdr_tmp).unwrap_or_default();
    let new_etag = hdr_text
        .lines()
        .find_map(|l| {
            let low = l.to_ascii_lowercase();
            low.strip_prefix("etag:")
                .and_then(|_| l.split_once(':').map(|(_, v)| v.trim().to_string()))
        })
        .or(prev_etag);
    let _ = fs::remove_file(&hdr_tmp);

    if status_code == "304" {
        let _ = fs::remove_file(&body_tmp);
        if let Some(inv) = prev {
            return Ok(InventorySyncReport {
                source_url: source_url.to_string(),
                status: "up_to_date".to_string(),
                etag: new_etag,
                total_sectors: inv.total_sectors,
                total_epochs: inv.total_epochs,
                total_stars_tracked: inv.total_stars_tracked,
                total_planet_candidates: inv.total_planet_candidates,
                total_known_systems: inv.total_known_systems,
                new_sectors_found: Vec::new(),
                updated_at: inv.updated_at,
            });
        }
    }

    if status_code != "200" {
        let _ = fs::remove_file(&body_tmp);
        return Err(io::Error::other(format!(
            "Inventory sync returned HTTP {status_code} from {source_url}"
        )));
    }

    let body = fs::read(&body_tmp)?;
    let _ = fs::remove_file(&body_tmp);
    let inv: CommunityInventory = serde_json::from_slice(&body).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Invalid inventory JSON: {e}"),
        )
    })?;

    if let Some(parent) = local_cache_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(local_cache_path, &body)?;
    if let Some(ref et) = new_etag {
        let _ = fs::write(&etag_path, et);
    }

    let new_sectors_found: Vec<String> = inv
        .sectors
        .iter()
        .map(|s| s.sector_id.clone())
        .filter(|id| !prev_sectors.contains(id))
        .collect();

    Ok(InventorySyncReport {
        source_url: source_url.to_string(),
        status: "updated".to_string(),
        etag: new_etag,
        total_sectors: inv.total_sectors,
        total_epochs: inv.total_epochs,
        total_stars_tracked: inv.total_stars_tracked,
        total_planet_candidates: inv.total_planet_candidates,
        total_known_systems: inv.total_known_systems,
        new_sectors_found,
        updated_at: inv.updated_at,
    })
}

/// Fits a constant-velocity tangent-plane sky trajectory to `(t_sec, ra_deg, dec_deg)` points,
/// returning `(vx_east_arcsec_hr, vy_north_arcsec_hr, rms_arcsec, total_disp_arcsec)`.
fn fit_tangent_plane_sky_track(pts: &[(f64, f64, f64)]) -> Option<(f64, f64, f64, f64)> {
    if pts.len() < 2 {
        return None;
    }
    let ra0 = pts[0].1;
    let dec0 = pts[0].2;
    let cos_dec = dec0.to_radians().cos();
    let t0 = pts[0].0;
    let n = pts.len() as f64;
    let mut ts = Vec::with_capacity(pts.len());
    let mut xs = Vec::with_capacity(pts.len());
    let mut ys = Vec::with_capacity(pts.len());
    for &(t_sec, ra, dec) in pts {
        let mut dra = ra - ra0;
        if dra > 180.0 {
            dra -= 360.0;
        } else if dra < -180.0 {
            dra += 360.0;
        }
        ts.push((t_sec - t0) / 3600.0);
        xs.push(dra * cos_dec * 3600.0);
        ys.push((dec - dec0) * 3600.0);
    }
    let mt = ts.iter().sum::<f64>() / n;
    let mx = xs.iter().sum::<f64>() / n;
    let my = ys.iter().sum::<f64>() / n;
    let (mut stt, mut stx, mut sty) = (0.0, 0.0, 0.0);
    for i in 0..pts.len() {
        let dt = ts[i] - mt;
        stt += dt * dt;
        stx += dt * (xs[i] - mx);
        sty += dt * (ys[i] - my);
    }
    if stt <= 1e-8 {
        return None;
    }
    let vx = stx / stt;
    let vy = sty / stt;
    let mut sq = 0.0;
    for i in 0..pts.len() {
        let dt = ts[i] - mt;
        let ex = xs[i] - (mx + vx * dt);
        let ey = ys[i] - (my + vy * dt);
        sq += ex * ex + ey * ey;
    }
    let rms = (sq / n).sqrt();
    let disp = (xs[pts.len() - 1] - xs[0]).hypot(ys[pts.len() - 1] - ys[0]);
    Some((vx, vy, rms, disp))
}

/// Coalesces multi-detector moving Solar System trajectories (Astra P0 #5 / P1 #9, e.g.
/// `gbtds_f1_wfi10 -> gbtds_f1_wfi01` and `gbtds_f4_wfi17 -> gbtds_f4_wfi14`) into a single
/// counted `InventoryMover` using exact tangent-plane `(RA*cos(Dec), Dec, UTC)` linear fits
/// (`joint RMS <= 0.35"`, speed agreement <= 15%, direction agreement <= 12°, gap <= 6 h).
fn coalesce_cross_detector_movers(
    movers_by_id: BTreeMap<String, InventoryMover>,
    sky_pts_by_id: &BTreeMap<String, Vec<(f64, f64, f64)>>,
) -> Vec<InventoryMover> {
    struct Entry {
        mover: InventoryMover,
        pts: Vec<(f64, f64, f64)>,
        t_min: f64,
        t_max: f64,
        vel: Option<(f64, f64)>,
    }

    let mut entries: Vec<Entry> = movers_by_id
        .into_iter()
        .map(|(id, mover)| {
            let mut pts = sky_pts_by_id.get(&id).cloned().unwrap_or_default();
            pts.sort_by(|a, b| a.0.total_cmp(&b.0));
            let t_min = pts.first().map(|p| p.0).unwrap_or(f64::INFINITY);
            let t_max = pts.last().map(|p| p.0).unwrap_or(f64::NEG_INFINITY);
            let vel = fit_tangent_plane_sky_track(&pts).map(|(vx, vy, _, _)| (vx, vy));
            Entry {
                mover,
                pts,
                t_min,
                t_max,
                vel,
            }
        })
        .collect();

    entries.sort_by(|a, b| {
        a.mover
            .region_id
            .cmp(&b.mover.region_id)
            .then_with(|| a.t_min.total_cmp(&b.t_min))
            .then_with(|| a.mover.sector_id.cmp(&b.mover.sector_id))
            .then_with(|| a.mover.track_id.cmp(&b.mover.track_id))
    });

    type SkyFit = (f64, f64, f64, f64);
    type BestMatch = (usize, f64, SkyFit, Vec<(f64, f64, f64)>);
    let mut merged: Vec<Entry> = Vec::with_capacity(entries.len());
    for cand in entries {
        let mut best_match: Option<BestMatch> = None;
        if let Some((cvx, cvy)) = cand.vel {
            let cspd = cvx.hypot(cvy);
            if cspd >= 1.0 && cand.pts.len() >= 2 {
                for (mi, existing) in merged.iter().enumerate() {
                    if existing.mover.region_id != cand.mover.region_id
                        || existing.mover.sector_id == cand.mover.sector_id
                        || existing.mover.detector == cand.mover.detector
                        || existing
                            .mover
                            .linked_sectors
                            .contains(&cand.mover.sector_id)
                        || existing
                            .mover
                            .linked_detectors
                            .contains(&cand.mover.detector)
                    {
                        continue;
                    }
                    let Some((evx, evy)) = existing.vel else {
                        continue;
                    };
                    let espd = evx.hypot(evy);
                    if espd < 1.0 {
                        continue;
                    }
                    // Non-overlapping chronological segments separated by <= 6 hours
                    let gap_hr = (cand.t_min - existing.t_max) / 3600.0;
                    if !(0.0..=6.0).contains(&gap_hr) {
                        continue;
                    }
                    // Speed agreement <= 15% and direction agreement <= 12 deg
                    let spd_diff = (cspd - espd).abs() / cspd.max(espd);
                    let cos_ang = ((cvx * evx + cvy * evy) / (cspd * espd)).clamp(-1.0, 1.0);
                    let ang_deg = cos_ang.acos().to_degrees();
                    if spd_diff > 0.15 || ang_deg > 12.0 {
                        continue;
                    }
                    let mut combined = Vec::with_capacity(existing.pts.len() + cand.pts.len());
                    combined.extend_from_slice(&existing.pts);
                    combined.extend_from_slice(&cand.pts);
                    combined.sort_by(|a, b| a.0.total_cmp(&b.0));
                    if let Some(fit) = fit_tangent_plane_sky_track(&combined) {
                        let (_, _, joint_rms, _) = fit;
                        if joint_rms <= 0.35 && best_match.as_ref().is_none_or(|b| joint_rms < b.1)
                        {
                            best_match = Some((mi, joint_rms, fit, combined));
                        }
                    }
                }
            }
        }
        if let Some((mi, _rms, (jvx, jvy, jrms, jdisp), combined)) = best_match {
            let ex = &mut merged[mi];
            if ex.mover.linked_sectors.is_empty() {
                ex.mover.linked_sectors.push(ex.mover.sector_id.clone());
            }
            if !ex.mover.linked_sectors.contains(&cand.mover.sector_id) {
                ex.mover.linked_sectors.push(cand.mover.sector_id.clone());
            }
            if ex.mover.linked_detectors.is_empty() {
                ex.mover.linked_detectors.push(ex.mover.detector.clone());
            }
            if !ex.mover.linked_detectors.contains(&cand.mover.detector) {
                ex.mover.linked_detectors.push(cand.mover.detector.clone());
            }
            if ex.mover.contributor != cand.mover.contributor {
                if ex.mover.linked_contributors.is_empty() {
                    ex.mover
                        .linked_contributors
                        .push(ex.mover.contributor.clone());
                }
                if !ex
                    .mover
                    .linked_contributors
                    .contains(&cand.mover.contributor)
                {
                    ex.mover
                        .linked_contributors
                        .push(cand.mover.contributor.clone());
                }
            }
            let total_det = ex.mover.detections + cand.mover.detections;
            let weighted_snr = (ex.mover.median_snr * ex.mover.detections as f32
                + cand.mover.median_snr * cand.mover.detections as f32)
                / total_det.max(1) as f32;
            let jspd = jvx.hypot(jvy);
            let (regime, threat) = crate::transients::classify_mover_regime_and_threat(jspd);
            let merged_conf = crate::confidence::evaluate_mover_confidence(
                total_det,
                true,
                jrms / 0.11,
                jdisp / 0.11,
                weighted_snr as f64,
                0,
            );
            ex.mover.detections = total_det;
            ex.mover.speed_arcsec_hr = (jspd * 100.0).round() / 100.0;
            ex.mover.total_disp_arcsec = (jdisp * 100.0).round() / 100.0;
            ex.mover.linear_rms_arcsec = (jrms * 1000.0).round() / 1000.0;
            ex.mover.median_snr = (weighted_snr * 10.0).round() / 10.0;
            ex.mover.start_ra_deg = (combined[0].1 * 1e6).round() / 1e6;
            ex.mover.start_dec_deg = (combined[0].2 * 1e6).round() / 1e6;
            let last = combined.last().unwrap();
            ex.mover.end_ra_deg = (last.1 * 1e6).round() / 1e6;
            ex.mover.end_dec_deg = (last.2 * 1e6).round() / 1e6;
            ex.mover.orbital_regime = Some(regime.to_string());
            ex.mover.threat_class = Some(threat.to_string());
            ex.mover.confidence = Some(merged_conf.confidence_label().to_string());
            ex.mover.confidence_reasons = merged_conf.reason_strings();
            ex.mover.confidence_policy_version = Some(merged_conf.policy_version);
            ex.pts = combined;
            ex.t_min = ex.pts[0].0;
            ex.t_max = ex.pts.last().unwrap().0;
            ex.vel = Some((jvx, jvy));
        } else {
            merged.push(cand);
        }
    }

    merged.into_iter().map(|e| e.mover).collect()
}
