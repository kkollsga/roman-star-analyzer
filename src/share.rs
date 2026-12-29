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

use crate::archive::{ApertureChoice, ExtractionProfile, RomanArchive};
use crate::registry::CandidateRegistry;
use crate::timeseries::{
    reanalyze_archive, verify_archive_with_replay, ProofPacket, ReanalyzeConfig,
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

/// Maximum total byte size of a single contributed sector shard (25 MiB).
pub const MAX_CONTRIBUTION_TOTAL_BYTES: u64 = 25 * 1024 * 1024;
/// Maximum byte size of any individual file in a contributed shard (5 MiB).
pub const MAX_CONTRIBUTION_FILE_BYTES: u64 = 5 * 1024 * 1024;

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
    pub master_stars_count: usize,
    pub time_span_hours: f64,
    pub profile_digest: String,
    pub catalog_digest: String,
    pub snapshot_digest: String,
    pub trust_tier: String,
    pub contributors: Vec<String>,
    pub shard_path: String,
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
    pub ra_deg: f64,
    pub dec_deg: f64,
    pub median_ab_mag: f32,
    pub epoch_count: usize,
    pub trust_tier: String,
    pub contributor: String,
}

/// Canonical machine-readable community progress index (`inventory/community_inventory.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommunityInventory {
    pub schema_version: u32,
    pub repo: String,
    pub profile_version: String,
    pub profile_digest: String,
    pub updated_at: String,
    pub total_sectors: usize,
    pub total_epochs: usize,
    pub total_stars_tracked: usize,
    pub total_planet_candidates: usize,
    pub total_known_systems: usize,
    pub contributors: Vec<String>,
    pub sectors: Vec<InventorySector>,
    pub discoveries: Vec<InventoryDiscovery>,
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

fn utc_date_only() -> String {
    // Use `date -u +%Y-%m-%d` so zero extra crates are needed; fallback cleanly if unavailable.
    Command::new("date")
        .args(["-u", "+%Y-%m-%d"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| s.len() == 10)
        .unwrap_or_else(|| "2026-01-01".to_string())
}

fn utc_iso_now() -> String {
    Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| s.ends_with('Z'))
        .unwrap_or_else(|| "2026-01-01T00:00:00Z".to_string())
}

fn check_shard_size_limits(root: &Path) -> io::Result<(u64, Vec<String>)> {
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

/// Exports a strictly sanitized, privacy-stripped, zero-trust Contribution Shard ready for a GitHub PR.
pub fn export_contribution_shard(
    archive_dir: &Path,
    out_dir: &Path,
    contributor: &str,
    sector_id: &str,
    region_id: &str,
    tile_gx: Option<u32>,
    tile_gy: Option<u32>,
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
    let val = src.validate()?;
    if !val.valid {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Archive failed validation before export: {:?}", val.errors),
        ));
    }
    let manifest = src.load_manifest()?;
    let expected_profile = ExtractionProfile::default();
    let expected_digest = expected_profile.digest();
    if manifest.profile_digest != expected_digest {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Archive profile_digest {} does not match current canonical profile {} ({})",
                manifest.profile_digest, expected_digest, expected_profile.algorithm_version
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

    if out_dir.exists() {
        fs::remove_dir_all(out_dir)?;
    }
    fs::create_dir_all(out_dir.join("epochs"))?;
    fs::create_dir_all(out_dir.join("analysis"))?;

    // Copy canonical manifest + catalog + compressed epoch shards (NEVER raw/ or local paths!).
    fs::copy(
        archive_dir.join("manifest.json"),
        out_dir.join("manifest.json"),
    )?;
    for cat_name in ["catalog.rcc1", "catalog.json"] {
        let p = archive_dir.join(cat_name);
        if p.exists() {
            fs::copy(&p, out_dir.join(cat_name))?;
        }
    }
    for ep in &manifest.epochs {
        let src_ep = archive_dir.join(&ep.epoch_file);
        let dst_ep = out_dir.join(&ep.epoch_file);
        if let Some(parent) = dst_ep.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(&src_ep, &dst_ep)?;
    }

    // Copy sanitized proof_packets.json and candidate_registry.json (stripping local absolute `archiveDir`!)
    let mut packets: Vec<ProofPacket> = Vec::new();
    let pp_src = archive_dir.join("analysis").join("proof_packets.json");
    if pp_src.exists() {
        let bytes = fs::read(&pp_src)?;
        packets = serde_json::from_slice(&bytes).unwrap_or_default();
        fs::write(out_dir.join("analysis").join("proof_packets.json"), bytes)?;
    }
    let mut reg_opt: Option<CandidateRegistry> = None;
    let reg_src = archive_dir.join("analysis").join("candidate_registry.json");
    if reg_src.exists() {
        if let Ok(mut reg) = serde_json::from_slice::<CandidateRegistry>(&fs::read(&reg_src)?) {
            // Strip absolute local filesystem path for privacy!
            reg.archive_dir = format!("contributions/{sector_id}/{contributor}");
            fs::write(
                out_dir.join("analysis").join("candidate_registry.json"),
                serde_json::to_vec_pretty(&reg).map_err(io::Error::other)?,
            )?;
            reg_opt = Some(reg);
        }
    }

    let claims_planet = packets_claim_planet(&packets, reg_opt.as_ref());
    let (mut total_bytes, size_errs) = check_shard_size_limits(out_dir)?;
    if !size_errs.is_empty() {
        let _ = fs::remove_dir_all(out_dir);
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            size_errs.join("; "),
        ));
    }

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
        total_bytes,
    };

    let meta_bytes = serde_json::to_vec_pretty(&meta).map_err(io::Error::other)?;
    total_bytes += meta_bytes.len() as u64;
    meta.total_bytes = total_bytes;
    fs::write(
        out_dir.join("contribution.json"),
        serde_json::to_vec_pretty(&meta).map_err(io::Error::other)?,
    )?;

    Ok(meta)
}

/// Zero-trust verifier run by GitHub Actions CI (and locally) on any untrusted Contribution Shard.
/// Enforces STScI S3 origin allowlist, size bounds, canonical profile digest, SHA-256 integrity,
/// offline reanalysis consistency, and deterministic NASA S3 replay (100% full-epoch replay whenever
/// any planet candidate is claimed!).
pub fn verify_contribution_shard(
    shard_dir: &Path,
    replay_sample: usize,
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
    let canonical_profile = ExtractionProfile::default();
    let canonical_digest = canonical_profile.digest();
    let profile_match_ok = manifest.profile_digest == canonical_digest
        && meta.profile_digest == canonical_digest
        && meta.catalog_digest == manifest.catalog_digest
        && meta.snapshot_digest == manifest.snapshot_digest;
    if !profile_match_ok {
        errors.push(format!(
            "Digest/profile mismatch: manifest={} meta={} expected={}",
            manifest.profile_digest, meta.profile_digest, canonical_digest
        ));
    }

    let mut origin_allowlist_ok = !manifest.epochs.is_empty();
    for ep in &manifest.epochs {
        if !is_official_stsci_uri(&ep.source_uri) {
            origin_allowlist_ok = false;
            errors.push(format!(
                "Disallowed non-STScI sourceUri on {}: {}",
                ep.obs_id, ep.source_uri
            ));
        }
    }

    // Independently re-run offline r25 reanalysis to check whether real data produces any planet candidate!
    let mut verified_planet_candidates = 0usize;
    let mut verified_known_variables = 0usize;
    let mut full_replay_required = meta.claims_planet_candidate;

    if structural_valid {
        let re_cfg = ReanalyzeConfig {
            aperture: ApertureChoice::R25,
            ..Default::default()
        };
        if let Ok((_sum, packets)) = reanalyze_archive(&archive, &re_cfg) {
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
    }

    // Perform deterministic NASA STScI S3 replay (`replay_sample` epochs, or 100% if planet claimed!).
    // When full-epoch replay is required (planet claims), ALSO require exact payload parity on every
    // replayed epoch so no individual candidate can hide behind an aggregate 99.9% tolerance!
    let target_replay = if full_replay_required {
        manifest.epochs.len()
    } else {
        replay_sample
    };
    let (epochs_replayed, replay_passed, all_exact) = if target_replay > 0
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
    let canonical_digest = ExtractionProfile::default().digest();
    if manifest.profile_digest != canonical_digest {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Archive profile_digest does not match current canonical profile",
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
    let canonical_profile = ExtractionProfile::default();
    let canonical_digest = canonical_profile.digest();

    let mut sectors_by_key: BTreeMap<String, InventorySector> = BTreeMap::new();
    let mut discoveries_by_id: BTreeMap<String, InventoryDiscovery> = BTreeMap::new();
    let mut all_contributors: BTreeSet<String> = BTreeSet::new();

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
        let Ok(arc) = RomanArchive::open_existing(&arc_dir) else {
            continue;
        };
        let Ok(val) = arc.validate() else {
            continue;
        };
        if !val.valid {
            continue;
        }
        let Ok(manifest) = arc.load_manifest() else {
            continue;
        };
        if manifest.profile_digest != canonical_digest {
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
                    && r.profile_digest == canonical_digest
                    && !r.catalog_digest.is_empty()
                    && r.catalog_digest == manifest.catalog_digest
                    && !r.snapshot_digest.is_empty()
                    && r.snapshot_digest == manifest.snapshot_digest
            })
        else {
            continue;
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

        let rel_path = arc_dir
            .strip_prefix(std::env::current_dir().unwrap_or_default())
            .unwrap_or(&arc_dir)
            .display()
            .to_string();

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
                epochs_count: manifest.epochs.len(),
                master_stars_count: manifest.master_stars_count,
                time_span_hours: manifest.time_span_hours(),
                profile_digest: manifest.profile_digest.clone(),
                catalog_digest: manifest.catalog_digest.clone(),
                snapshot_digest: manifest.snapshot_digest.clone(),
                trust_tier: receipt.trust_tier.clone(),
                contributors: Vec::new(),
                shard_path: rel_path.clone(),
            });
        let same_verified_snapshot = entry.snapshot_digest == manifest.snapshot_digest;
        if !entry.contributors.contains(&contributor) {
            entry.contributors.push(contributor.clone());
        }
        if same_verified_snapshot && entry.contributors.len() >= 2 {
            entry.trust_tier = "consensus_verified".to_string();
        }
        if manifest.epochs.len() > entry.epochs_count {
            entry.epochs_count = manifest.epochs.len();
            entry.time_span_hours = manifest.time_span_hours();
            entry.snapshot_digest = manifest.snapshot_digest.clone();
        }

        // Independently regenerate Proof Packets via offline `reanalyze_archive` instead of
        // blindly trusting contributor-submitted `proof_packets.json`!
        let re_cfg = ReanalyzeConfig {
            aperture: ApertureChoice::R25,
            ..Default::default()
        };
        let Ok((_sum, packets)) = reanalyze_archive(&arc, &re_cfg) else {
            continue;
        };
        let reg: Option<CandidateRegistry> =
            fs::read(arc_dir.join("analysis").join("candidate_registry.json"))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .filter(|r: &CandidateRegistry| {
                    !r.catalog_digest.is_empty() && r.catalog_digest == manifest.catalog_digest
                });
        let reg_map: BTreeMap<usize, &_> = reg
            .as_ref()
            .map(|r| r.entries.iter().map(|e| (e.star_id, e)).collect())
            .unwrap_or_default();

        for p in packets {
            if p.vetting_status != "PASS" {
                continue;
            }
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
            let is_known = vsx_name.is_some() || gaia_var;
            let is_planet = !is_known
                && (p.classification == "transit_candidate"
                    || p.classification == "microlensing_planet_candidate");
            if !is_known && !is_planet {
                continue;
            }
            let tier = if is_planet {
                "planet_candidate"
            } else {
                "known_system_redetected"
            };
            let cand_id = re
                .map(|e| e.candidate_id.clone())
                .unwrap_or_else(|| format!("Star #{}", p.star_id));
            let name = vsx_name
                .or_else(|| {
                    re.and_then(|e| e.gaia_dr3.as_ref())
                        .map(|g| format!("Gaia DR3 {}", g.source_id))
                })
                .unwrap_or_else(|| cand_id.clone());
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
                    ra_deg: p.ra_deg.unwrap_or(0.0),
                    dec_deg: p.dec_deg.unwrap_or(0.0),
                    median_ab_mag: p.median_ab_mag,
                    epoch_count: p.light_curve.len(),
                    trust_tier: entry.trust_tier.clone(),
                    contributor: contributor.clone(),
                },
            );
        }
    }

    let sectors: Vec<InventorySector> = sectors_by_key.into_values().collect();
    let discoveries: Vec<InventoryDiscovery> = discoveries_by_id.into_values().collect();
    let total_epochs: usize = sectors.iter().map(|s| s.epochs_count).sum();
    let total_stars_tracked: usize = sectors.iter().map(|s| s.master_stars_count).sum();
    let total_planet_candidates = discoveries
        .iter()
        .filter(|d| d.tier == "planet_candidate" || d.tier == "confirmed_planet")
        .count();
    let total_known_systems = discoveries
        .iter()
        .filter(|d| d.tier == "known_system_redetected")
        .count();

    let inv = CommunityInventory {
        schema_version: 1,
        repo: "kkollsga/roman-star-analyzer".to_string(),
        profile_version: canonical_profile.algorithm_version,
        profile_digest: canonical_digest,
        updated_at: utc_iso_now(),
        total_sectors: sectors.len(),
        total_epochs,
        total_stars_tracked,
        total_planet_candidates,
        total_known_systems,
        contributors: all_contributors.into_iter().collect(),
        sectors,
        discoveries,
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
    Ok(inv)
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
