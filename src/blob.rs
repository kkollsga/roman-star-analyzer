//! GitHub Releases binary archive bundle (`RCAB1`) storage & zero-trust hydration.
//!
//! Keeps Git repositories lightweight (< 20 MB even across thousands of Roman sectors) by
//! offloading bulky binary `catalog.rcc1` + `epochs/*.rce3.lz4` (+ optional `stamps/`) into
//! immutable GitHub Release assets while keeping human-readable JSON manifests, proof packets,
//! isolated candidate pixel frames, registries, verification receipts, and `blob_ref.json`
//! pointers right inside Git.
//!
//! Security & Zero-Trust Guarantees:
//! - Strict origin allowlist: `blob_ref.download_url` MUST point to an official GitHub Release
//!   download URL for this repository (`https://github.com/<repo>/releases/download/...rcab.gz`).
//! - Cryptographic binding: every downloaded blob's SHA-256 is verified BEFORE unpacking, and
//!   every unpacked archive is validated against `manifest.json` (`RomanArchive::validate()` +
//!   exact `snapshot_digest` and `catalog_digest` match).
//! - Path-traversal protection: `RCAB1` strictly rejects symlinks, absolute paths, `..`, and any
//!   entry outside `catalog.rcc1`, `epochs/<file>`, or `stamps/<file>`.
//! - Read-only Git checkout: hydration always unpacks into a gitignored local cache
//!   (`out/blob_cache/<sector>/<handle>/<snap12>/`) so tracked `contributions/` are never dirtied.

use crate::archive::{sha256_file, RomanArchive};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

pub const DEFAULT_RELEASE_REPO: &str = "kkollsga/roman-star-analyzer";
pub const DEFAULT_RELEASE_TAG: &str = "roman-archive-data-v1";
const RCAB1_MAGIC: &[u8; 8] = b"RCAB1\0\0\0";
const MAX_RCAB1_FILES: u32 = 4096;
const MAX_RCAB1_ENTRY_BYTES: u64 = 128 * 1024 * 1024; // 128 MiB safety cap per file

/// Pointer file (`contributions/<sector>/<handle>/blob_ref.json`) replacing offloaded binary
/// `catalog.rcc1` + `epochs/*.rce3.lz4` files in Git with an immutable GitHub Release asset.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlobRef {
    pub schema_version: u32,
    pub storage: String,
    pub release_tag: String,
    pub asset_name: String,
    pub download_url: String,
    pub sha256: String,
    pub bytes: u64,
    pub snapshot_digest: String,
    pub catalog_digest: String,
    pub epochs_count: usize,
}

/// Validates that `url` is an official GitHub Release download URL for `DEFAULT_RELEASE_REPO`.
pub fn is_official_release_blob_url(url: &str) -> bool {
    let prefix = format!("https://github.com/{DEFAULT_RELEASE_REPO}/releases/download/");
    if !url.starts_with(&prefix) || !url.ends_with(".rcab.gz") {
        return false;
    }
    if url.contains("..") || url.contains('?') || url.contains('#') || url.contains('\\') {
        return false;
    }
    let rest = &url[prefix.len()..];
    let mut parts = rest.split('/');
    let Some(tag) = parts.next() else {
        return false;
    };
    let Some(asset) = parts.next() else {
        return false;
    };
    if parts.next().is_some() || tag.is_empty() || asset.is_empty() {
        return false;
    }
    let valid_seg = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    valid_seg(tag) && valid_seg(asset)
}

/// Returns true if `shard_dir` is a thin shard whose binary `catalog.rcc1`/`epochs/` have been
/// offloaded to GitHub Releases (`blob_ref.json` present, local `catalog.rcc1` absent).
pub fn is_thin_shard(shard_dir: &Path) -> bool {
    shard_dir.join("blob_ref.json").is_file() && !shard_dir.join("catalog.rcc1").is_file()
}

/// Loads and validates `blob_ref.json` from `shard_dir` (strictly checking official GitHub
/// Release origin, valid basename `asset_name` matching the URL tail, and SHA-256 format).
pub fn load_blob_ref(shard_dir: &Path) -> io::Result<BlobRef> {
    let p = shard_dir.join("blob_ref.json");
    let bytes = fs::read(&p)?;
    let br: BlobRef = serde_json::from_slice(&bytes)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("blob_ref.json: {e}")))?;
    if br.schema_version != 1 || br.storage != "github_release" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Unsupported blob_ref schemaVersion={} storage='{}'",
                br.schema_version, br.storage
            ),
        ));
    }
    if br.sha256.len() != 64 || !br.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid blob_ref sha256 digest",
        ));
    }
    if !is_official_release_blob_url(&br.download_url) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "Refusing untrusted release blob URL '{}' (must be under https://github.com/{}/releases/download/)",
                br.download_url, DEFAULT_RELEASE_REPO
            ),
        ));
    }
    let url_basename = br.download_url.rsplit('/').next().unwrap_or("");
    let valid_asset = !br.asset_name.is_empty()
        && br.asset_name.len() <= 160
        && br.asset_name.ends_with(".rcab.gz")
        && br.asset_name == url_basename
        && !br.asset_name.contains("..")
        && br
            .asset_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    if !valid_asset {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Unsafe or mismatched blob_ref assetName '{}' (URL basename '{}')",
                br.asset_name, url_basename
            ),
        ));
    }
    Ok(br)
}

fn validate_rcab_rel_path(rel: &str) -> io::Result<()> {
    if rel.is_empty() || rel.len() > 256 || rel.contains('\\') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Invalid RCAB1 entry path '{rel}'"),
        ));
    }
    let p = Path::new(rel);
    for comp in p.components() {
        match comp {
            Component::Normal(_) => {}
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Unsafe RCAB1 entry path '{rel}'"),
                ));
            }
        }
    }
    let ok = rel == "catalog.rcc1"
        || rel == "catalog.json"
        || (rel.starts_with("epochs/") && rel.matches('/').count() == 1)
        || (rel.starts_with("stamps/") && rel.matches('/').count() == 1)
        || (rel.starts_with("transients/") && rel.matches('/').count() == 1);
    if !ok {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("RCAB1 entry '{rel}' outside allowed binary paths"),
        ));
    }
    Ok(())
}

/// Packs a validated archive's binary files (`catalog.rcc1` + all manifest-referenced `epochs/`
/// and `stamps/`) into a deterministic gzipped `RCAB1` bundle `<out_dir>/<asset_name>` and
/// returns `(blob_path, BlobRef)`.
pub fn pack_shard_blob(
    shard_dir: &Path,
    out_dir: &Path,
    sector_id: &str,
    contributor: &str,
    release_tag: &str,
) -> io::Result<(PathBuf, BlobRef)> {
    let arc = RomanArchive::open_existing(shard_dir)?;
    let val = arc.validate()?;
    if !val.valid {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Cannot pack invalid archive '{}': {:?}",
                shard_dir.display(),
                val.errors
            ),
        ));
    }
    let manifest = arc.load_manifest()?;
    let mut rel_files: Vec<String> = Vec::new();
    for cat in ["catalog.rcc1", "catalog.json"] {
        if shard_dir.join(cat).is_file() {
            rel_files.push(cat.to_string());
        }
    }
    for ep in &manifest.epochs {
        rel_files.push(ep.epoch_file.clone());
        if let Some(ref sf) = ep.stamp_file {
            rel_files.push(sf.clone());
        }
        if let Some(ref tf) = ep.transient_file {
            rel_files.push(tf.clone());
        }
    }
    rel_files.sort();
    rel_files.dedup();
    for rel in &rel_files {
        validate_rcab_rel_path(rel)?;
    }

    let snap_short: String = manifest.snapshot_digest.chars().take(12).collect();
    let asset_name = format!("{sector_id}__{contributor}__{snap_short}.rcab.gz");
    fs::create_dir_all(out_dir)?;
    let blob_path = out_dir.join(&asset_name);

    {
        let out_file = File::create(&blob_path)?;
        let mut gz = GzEncoder::new(out_file, Compression::default());
        gz.write_all(RCAB1_MAGIC)?;
        gz.write_all(&(rel_files.len() as u32).to_le_bytes())?;
        for rel in &rel_files {
            let src_path = arc.resolve_safe_rel(rel)?;
            let data = fs::read(&src_path)?;
            let rel_bytes = rel.as_bytes();
            gz.write_all(&(rel_bytes.len() as u16).to_le_bytes())?;
            gz.write_all(rel_bytes)?;
            gz.write_all(&(data.len() as u64).to_le_bytes())?;
            gz.write_all(&data)?;
        }
        gz.finish()?;
    }

    let sha256 = sha256_file(&blob_path)?;
    let bytes = fs::metadata(&blob_path)?.len();
    let download_url = format!(
        "https://github.com/{DEFAULT_RELEASE_REPO}/releases/download/{release_tag}/{asset_name}"
    );
    let blob_ref = BlobRef {
        schema_version: 1,
        storage: "github_release".to_string(),
        release_tag: release_tag.to_string(),
        asset_name,
        download_url,
        sha256,
        bytes,
        snapshot_digest: manifest.snapshot_digest,
        catalog_digest: manifest.catalog_digest,
        epochs_count: manifest.epochs.len(),
    };
    Ok((blob_path, blob_ref))
}

/// Verifies `blob_path`'s exact SHA-256 digest and unpacks its `RCAB1` binary entries into
/// `dst_dir` (rejecting any unsafe or unexpected entry path).
pub fn unpack_blob_verified(
    blob_path: &Path,
    expected_sha256: &str,
    dst_dir: &Path,
) -> io::Result<usize> {
    let actual_sha = sha256_file(blob_path)?;
    if !actual_sha.eq_ignore_ascii_case(expected_sha256) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Release blob SHA-256 mismatch for '{}': expected {}, got {}",
                blob_path.display(),
                expected_sha256,
                actual_sha
            ),
        ));
    }

    let f = File::open(blob_path)?;
    let mut gz = GzDecoder::new(f);
    let mut magic = [0u8; 8];
    gz.read_exact(&mut magic)?;
    if &magic != RCAB1_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid RCAB1 bundle header magic",
        ));
    }
    let mut count_buf = [0u8; 4];
    gz.read_exact(&mut count_buf)?;
    let count = u32::from_le_bytes(count_buf);
    if count == 0 || count > MAX_RCAB1_FILES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Invalid RCAB1 entry count: {count}"),
        ));
    }

    if crate::timeseries::path_has_symlink_component(dst_dir) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "Refusing RCAB1 unpack into path with symlink component '{}'",
                dst_dir.display()
            ),
        ));
    }
    fs::create_dir_all(dst_dir)?;
    let dst_canon = fs::canonicalize(dst_dir)?;
    for _ in 0..count {
        let mut plen_buf = [0u8; 2];
        gz.read_exact(&mut plen_buf)?;
        let plen = u16::from_le_bytes(plen_buf) as usize;
        if plen == 0 || plen > 256 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid RCAB1 entry path length",
            ));
        }
        let mut pbuf = vec![0u8; plen];
        gz.read_exact(&mut pbuf)?;
        let rel = String::from_utf8(pbuf)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("UTF-8 path: {e}")))?;
        validate_rcab_rel_path(&rel)?;

        let mut dlen_buf = [0u8; 8];
        gz.read_exact(&mut dlen_buf)?;
        let dlen = u64::from_le_bytes(dlen_buf);
        if dlen > MAX_RCAB1_ENTRY_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("RCAB1 entry '{rel}' exceeds safety limit ({dlen} bytes)"),
            ));
        }
        let mut data = vec![0u8; dlen as usize];
        gz.read_exact(&mut data)?;

        let target = dst_dir.join(&rel);
        if crate::timeseries::path_has_symlink_component(&target) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "Refusing RCAB1 write through symlink at '{}'",
                    target.display()
                ),
            ));
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
            let parent_canon = fs::canonicalize(parent)?;
            if !parent_canon.starts_with(&dst_canon) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "RCAB1 entry '{}' escapes destination root",
                        target.display()
                    ),
                ));
            }
        }
        if let Ok(md) = fs::symlink_metadata(&target) {
            if md.file_type().is_symlink() || md.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "Refusing RCAB1 overwrite of non-regular path '{}'",
                        target.display()
                    ),
                ));
            }
        }
        fs::write(&target, &data)?;
    }

    Ok(count as usize)
}

/// Writes `blob_ref.json` into `shard_dir` and removes the offloaded binary `catalog.rcc1`,
/// `epochs/`, and `stamps/` files from Git (preserving `manifest.json`, `verification.json`,
/// `contribution.json`, and `analysis/*`). Returns bytes freed.
pub fn write_blob_ref_and_strip_binaries(shard_dir: &Path, blob_ref: &BlobRef) -> io::Result<u64> {
    let arc = RomanArchive::open_existing(shard_dir)?;
    let manifest = arc.load_manifest()?;
    if blob_ref.snapshot_digest != manifest.snapshot_digest
        || blob_ref.catalog_digest != manifest.catalog_digest
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "BlobRef digest does not match manifest.json; refusing to strip binaries",
        ));
    }
    if !is_official_release_blob_url(&blob_ref.download_url) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Refusing to write non-official BlobRef URL",
        ));
    }
    fs::write(
        shard_dir.join("blob_ref.json"),
        serde_json::to_vec_pretty(blob_ref).map_err(io::Error::other)?,
    )?;

    let mut freed = 0u64;
    for cat in ["catalog.rcc1", "catalog.json"] {
        let p = shard_dir.join(cat);
        if p.is_file() {
            freed += fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            fs::remove_file(&p)?;
        }
    }
    for sub in ["epochs", "stamps", "transients"] {
        let d = shard_dir.join(sub);
        if d.is_dir() {
            if let Ok(rd) = fs::read_dir(&d) {
                for e in rd.flatten() {
                    if let Ok(md) = e.metadata() {
                        if md.is_file() {
                            freed += md.len();
                        }
                    }
                }
            }
            fs::remove_dir_all(&d)?;
        }
    }
    Ok(freed)
}

/// Computes the deterministic cache directory path inside `cache_root` for a validated `BlobRef`.
pub fn cache_dir_for_blob_ref(cache_root: &Path, blob_ref: &BlobRef) -> PathBuf {
    let safe_stem: String = blob_ref
        .asset_name
        .trim_end_matches(".rcab.gz")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(80)
        .collect();
    let mut key_hasher = Sha256::new();
    key_hasher.update(blob_ref.asset_name.as_bytes());
    key_hasher.update(b":");
    key_hasher.update(blob_ref.sha256.as_bytes());
    let key_hex: String = key_hasher
        .finalize()
        .iter()
        .take(10)
        .map(|b| format!("{b:02x}"))
        .collect();
    cache_root.join(format!("{safe_stem}_{key_hex}"))
}

/// Ensures `shard_dir`'s binary `catalog.rcc1` + `epochs/` are available locally without mutating
/// tracked `contributions/`:
/// - If `shard_dir` already has local binaries, returns `shard_dir` directly (0 network, 0 copy).
/// - If `shard_dir` is a thin shard (`blob_ref.json`), returns a validated hydrated copy inside
///   `cache_root/<hash>/` (downloading from GitHub Releases only if not cached & `allow_online`).
pub fn hydrate_shard_to_cache(
    shard_dir: &Path,
    cache_root: &Path,
    allow_online: bool,
) -> io::Result<PathBuf> {
    if !is_thin_shard(shard_dir) {
        return Ok(shard_dir.to_path_buf());
    }
    let manifest_bytes = fs::read(shard_dir.join("manifest.json"))?;
    let manifest: crate::archive::ArchiveManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("manifest.json in thin shard: {e}"),
            )
        })?;
    let blob_ref = load_blob_ref(shard_dir)?;
    if blob_ref.snapshot_digest != manifest.snapshot_digest
        || blob_ref.catalog_digest != manifest.catalog_digest
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Thin shard '{}' blob_ref.json digest mismatch against manifest.json",
                shard_dir.display()
            ),
        ));
    }

    if crate::timeseries::path_has_symlink_component(cache_root) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "Refusing hydration into symlinked cache root '{}'",
                cache_root.display()
            ),
        ));
    }
    let cache_dir = cache_dir_for_blob_ref(cache_root, &blob_ref);

    // Reject a symlinked or non-directory `cache_dir` (or any symlink component) BEFORE any
    // validation, canonicalization, cleanup, or online download!
    if let Ok(meta) = fs::symlink_metadata(&cache_dir) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "Refusing to use or modify symlinked or non-directory cache entry '{}'",
                    cache_dir.display()
                ),
            ));
        }
    }
    if crate::timeseries::path_has_symlink_component(&cache_dir) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "Refusing to use cache path traversing a symlink '{}'",
                cache_dir.display()
            ),
        ));
    }

    // Fast path: already hydrated and validated on disk!
    if cache_dir.join("manifest.json").is_file() && cache_dir.join("catalog.rcc1").is_file() {
        if let Ok(arc) = RomanArchive::open_existing(&cache_dir) {
            if let Ok(val) = arc.validate() {
                if val.valid {
                    if let Ok(cm) = arc.load_manifest() {
                        if cm.snapshot_digest == manifest.snapshot_digest {
                            sync_thin_metadata_into_cache(shard_dir, &cache_dir)?;
                            return Ok(cache_dir);
                        }
                    }
                }
            }
        }
        // Only remove stale real directories strictly inside `cache_root` (never follow symlinks!).
        if fs::symlink_metadata(&cache_dir)
            .map(|m| m.is_dir() && !m.file_type().is_symlink())
            .unwrap_or(false)
        {
            if let (Ok(root_c), Ok(dir_c)) =
                (fs::canonicalize(cache_root), fs::canonicalize(&cache_dir))
            {
                if dir_c.starts_with(&root_c) && dir_c != root_c {
                    let _ = fs::remove_dir_all(&dir_c);
                }
            }
        }
    }

    if !allow_online {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "Offline mode: shard '{}' binary epochs are stored on GitHub Releases ({}); run `roman-star-analyzer hydrate --shard {}` first",
                shard_dir.display(),
                blob_ref.asset_name,
                shard_dir.display()
            ),
        ));
    }

    fs::create_dir_all(cache_root)?;
    let cache_root_canon = fs::canonicalize(cache_root)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    // Create an exclusive temporary staging directory (never removing a pre-existing path!).
    let mut stage_dir = None;
    for attempt in 0..32u32 {
        let cand = cache_root_canon.join(format!(
            ".hydrate_stage_{}_{}_{}",
            std::process::id(),
            nanos,
            attempt
        ));
        match fs::create_dir(&cand) {
            Ok(()) => {
                stage_dir = Some(cand);
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    let stage_dir = stage_dir.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Failed to allocate exclusive hydration staging directory",
        )
    })?;
    struct StageGuard(PathBuf);
    impl Drop for StageGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _guard = StageGuard(stage_dir.clone());

    let tmp_blob = stage_dir.join(&blob_ref.asset_name);
    let out = Command::new("curl")
        .args([
            "-fsSL",
            "--connect-timeout",
            "20",
            "--max-time",
            "300",
            "--retry",
            "3",
            "--retry-delay",
            "2",
            "-o",
            tmp_blob.to_str().unwrap_or(""),
            &blob_ref.download_url,
        ])
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "Failed to download GitHub Release blob '{}': {}",
            blob_ref.download_url,
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }

    let unpack_dir = stage_dir.join("arc");
    unpack_blob_verified(&tmp_blob, &blob_ref.sha256, &unpack_dir)?;
    sync_thin_metadata_into_cache(shard_dir, &unpack_dir)?;

    let hydrated_arc = RomanArchive::open_existing(&unpack_dir)?;
    let val = hydrated_arc.validate()?;
    if !val.valid {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Hydrated release blob '{}' failed archive validation: {:?}",
                blob_ref.asset_name, val.errors
            ),
        ));
    }
    let hm = hydrated_arc.load_manifest()?;
    if hm.snapshot_digest != manifest.snapshot_digest {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Hydrated release blob snapshot_digest mismatch against manifest.json",
        ));
    }

    let final_cache_dir = cache_dir_for_blob_ref(&cache_root_canon, &blob_ref);
    if !final_cache_dir.starts_with(&cache_root_canon) || final_cache_dir == cache_root_canon {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Hydration cache path escaped cache_root",
        ));
    }
    if let Ok(meta) = fs::symlink_metadata(&final_cache_dir) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Refusing to replace symlinked or non-directory cache destination",
            ));
        }
        let _ = fs::remove_dir_all(&final_cache_dir);
    }
    fs::rename(&unpack_dir, &final_cache_dir)?;
    Ok(final_cache_dir)
}

fn sync_thin_metadata_into_cache(shard_dir: &Path, cache_dir: &Path) -> io::Result<()> {
    if let Ok(meta) = fs::symlink_metadata(cache_dir) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Refusing to write metadata into symlinked or non-directory cache path",
            ));
        }
    }
    let cache_dir_canon = fs::canonicalize(cache_dir)?;

    let safe_copy_file = |src: &Path, dst_dir: &Path, name: &str| -> io::Result<()> {
        if !src.is_file() {
            return Ok(());
        }
        let dst_dir_canon = fs::canonicalize(dst_dir)?;
        if !dst_dir_canon.starts_with(&cache_dir_canon) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "Refusing to write metadata outside cache directory: {}",
                    dst_dir.display()
                ),
            ));
        }
        let dst = dst_dir_canon.join(name);
        if let Ok(meta) = fs::symlink_metadata(&dst) {
            if meta.file_type().is_symlink() || meta.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "Refusing to overwrite symlink or directory inside cache: {}",
                        dst.display()
                    ),
                ));
            }
        }
        fs::copy(src, &dst)?;
        Ok(())
    };

    for f in [
        "manifest.json",
        "contribution.json",
        "verification.json",
        "blob_ref.json",
    ] {
        safe_copy_file(&shard_dir.join(f), &cache_dir_canon, f)?;
    }

    let src_ana = shard_dir.join("analysis");
    if src_ana.is_dir() {
        let dst_ana = cache_dir_canon.join("analysis");
        if let Ok(meta) = fs::symlink_metadata(&dst_ana) {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "Refusing to follow symlinked analysis directory inside cache: {}",
                        dst_ana.display()
                    ),
                ));
            }
        } else {
            fs::create_dir(&dst_ana)?;
        }
        let dst_ana_canon = fs::canonicalize(&dst_ana)?;
        if !dst_ana_canon.starts_with(&cache_dir_canon) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Cache analysis directory escaped cache_dir",
            ));
        }
        for f in [
            "proof_packets.json",
            "candidate_registry.json",
            "candidate_stamps.json",
            "movers.json",
            "movers.ades.psv",
            "new_sources.json",
        ] {
            safe_copy_file(&src_ana.join(f), &dst_ana_canon, f)?;
        }
    }
    Ok(())
}
