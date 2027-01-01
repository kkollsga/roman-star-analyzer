use crate::archive::RomanArchive;
use crate::timeseries::ProofPacket;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

const ESA_GAIA_TAP_URL: &str = "https://gea.esac.esa.int/tap-server/tap/sync";
const VIZIER_MIRROR_URLS: &[&str] = &[
    "https://vizier.cds.unistra.fr/viz-bin/asu-tsv",
    "https://vizier.cfa.harvard.edu/viz-bin/asu-tsv",
    "https://vizier.china-vo.org/viz-bin/asu-tsv",
    "https://vizier.nao.ac.jp/viz-bin/asu-tsv",
];
const NASA_EXOPLANET_TAP_URL: &str = "https://exoplanetarchive.ipac.caltech.edu/TAP/sync";

static VIZIER_PREFERRED_MIRROR: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Configuration for cross-matching Proof Packet candidates against Gaia DR3, 2MASS, AAVSO VSX, and NASA Exoplanet Archive.
#[derive(Debug, Clone)]
pub struct CrossmatchConfig {
    pub radius_arcsec: f64,
    pub limit: usize,
    pub query_gaia: bool,
    pub query_vsx: bool,
    /// Query 2MASS IR (`II/246/out`) automatically for optical dropouts (`gaia` missing or `sep > 0.5"`).
    pub query_2mass: bool,
    /// Query NASA Exoplanet Archive (`pscomppars`) to flag independently re-detected confirmed exoplanets as wins.
    pub query_nasa_exoplanets: bool,
    /// Optional path to persistent local coordinate cache (`out/catalog_cache.json`) so previously
    /// resolved Gaia/VSX/2MASS/Exoplanet lookups resolve in 0 ms and rate-limited stars can be
    /// lazily backfilled later without refetching verified stars.
    pub cache_path: Option<PathBuf>,
}

impl Default for CrossmatchConfig {
    fn default() -> Self {
        Self {
            radius_arcsec: 2.0,
            limit: 25,
            query_gaia: true,
            query_vsx: true,
            query_2mass: true,
            query_nasa_exoplanets: true,
            cache_path: Some(PathBuf::from("out/catalog_cache.json")),
        }
    }
}

/// One sky-position record in the persistent local catalog lookup cache (`out/catalog_cache.json`).
/// Stores ONLY definitively verified catalog responses (never transient network/rate-limit errors!).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogCacheRecord {
    pub ra_deg: f64,
    pub dec_deg: f64,
    #[serde(default)]
    pub obs_epoch_yr: f64,
    #[serde(default)]
    pub gaia_radius_arcsec: f64,
    #[serde(default)]
    pub gaia_checked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gaia: Option<GaiaMatch>,
    #[serde(default)]
    pub vsx_radius_arcsec: f64,
    #[serde(default)]
    pub vsx_checked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vsx: Option<VsxMatch>,
    #[serde(default)]
    pub two_mass_radius_arcsec: f64,
    #[serde(default)]
    pub two_mass_checked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub two_mass: Option<TwoMassMatch>,
    #[serde(default)]
    pub exo_radius_arcsec: f64,
    #[serde(default)]
    pub exo_checked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exoplanet: Option<ConfirmedExoplanetMatch>,
}

/// Persistent local catalog lookup cache avoiding repeated Gaia DR3 / VSX / 2MASS / Exoplanet
/// network queries across rescans, infills, and lazy backfills.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogLookupCache {
    pub schema_version: u32,
    #[serde(default)]
    pub records_sha256: String,
    pub records: Vec<CatalogCacheRecord>,
}

impl CatalogLookupCache {
    /// Strict 0.01 yr (~3.6 day) epoch match tolerance so high-proper-motion stars NEVER stale-hit!
    const EPOCH_TOL_YR: f64 = 0.01;
    /// Schema v3 enforces exact coordinate-center keying & excludes untrusted registry seeding
    /// (cleanly invalidating any pre-fix v1/v2 cache files on upgrade!).
    const SCHEMA_VERSION: u32 = 3;

    fn compute_records_sha256(records: &[CatalogCacheRecord]) -> String {
        let canonical = serde_json::to_vec(records).unwrap_or_default();
        crate::archive::sha256_hex(&canonical)
    }

    pub fn load_or_empty(path: &Path) -> Self {
        let empty = CatalogLookupCache {
            schema_version: Self::SCHEMA_VERSION,
            records_sha256: Self::compute_records_sha256(&[]),
            records: Vec::new(),
        };
        // Reject symlinked cache files on load
        if let Ok(meta) = fs::symlink_metadata(path) {
            if meta.file_type().is_symlink() {
                return empty;
            }
        }
        let Ok(bytes) = fs::read(path) else {
            return empty;
        };
        let Ok(cache) = serde_json::from_slice::<CatalogLookupCache>(&bytes) else {
            return empty;
        };
        if cache.schema_version != Self::SCHEMA_VERSION
            || cache.records_sha256.is_empty()
            || cache.records_sha256 != Self::compute_records_sha256(&cache.records)
        {
            return empty;
        }
        cache
    }

    /// Merges any definitively checked fields from `other` into `self` (preserving wider search radii).
    pub fn merge_from(&mut self, other: &CatalogLookupCache) {
        for r in &other.records {
            if r.gaia_checked {
                self.record_gaia(
                    r.ra_deg,
                    r.dec_deg,
                    r.gaia_radius_arcsec,
                    r.obs_epoch_yr,
                    r.gaia.clone(),
                );
            }
            if r.vsx_checked {
                self.record_vsx(r.ra_deg, r.dec_deg, r.vsx_radius_arcsec, r.vsx.clone());
            }
            if r.two_mass_checked {
                self.record_2mass(
                    r.ra_deg,
                    r.dec_deg,
                    r.two_mass_radius_arcsec,
                    r.two_mass.clone(),
                );
            }
            if r.exo_checked {
                self.record_exoplanet(
                    r.ra_deg,
                    r.dec_deg,
                    r.exo_radius_arcsec,
                    r.exoplanet.clone(),
                );
            }
        }
    }

    pub fn save_atomic(&self, path: &Path) -> io::Result<()> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

        struct LockGuard(PathBuf);
        impl Drop for LockGuard {
            fn drop(&mut self) {
                let _ = fs::remove_file(&self.0);
            }
        }

        // Reject symlinked destination file or symlinked target directory (without tripping on
        // OS-level root symlinks like macOS `/var -> /private/var` or `/tmp -> /private/tmp`).
        if let Ok(meta) = fs::symlink_metadata(path) {
            if meta.file_type().is_symlink() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "Refusing to overwrite symlinked catalog cache {}",
                        path.display()
                    ),
                ));
            }
        }
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                if let Ok(meta) = fs::symlink_metadata(parent) {
                    if meta.file_type().is_symlink() {
                        return Err(io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            format!(
                                "Refusing to write catalog cache into symlinked directory {}",
                                parent.display()
                            ),
                        ));
                    }
                }
                fs::create_dir_all(parent)?;
                if fs::symlink_metadata(parent)?.file_type().is_symlink() {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "Refusing to write catalog cache into symlinked directory",
                    ));
                }
            }
        }

        let base_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("catalog_cache.json");

        // Cross-process exclusive lock file (`O_CREAT | O_EXCL`) serializing the entire
        // read -> merge -> temp-write -> rename critical section across simultaneous processes!
        let lock_path = path.with_file_name(format!(".{base_name}.lock"));
        if let Ok(meta) = fs::symlink_metadata(&lock_path) {
            if meta.file_type().is_symlink() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "Refusing to use symlinked catalog cache lock {}",
                        lock_path.display()
                    ),
                ));
            }
        }
        let mut _lock_guard = None;
        for _attempt in 0..500 {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(mut lf) => {
                    let _ = writeln!(lf, "{}", std::process::id());
                    _lock_guard = Some(LockGuard(lock_path.clone()));
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    // Break abandoned stale lock files (> 30s old) only if non-symlink
                    if let Ok(meta) = fs::symlink_metadata(&lock_path) {
                        if meta.file_type().is_symlink() {
                            return Err(io::Error::new(
                                io::ErrorKind::PermissionDenied,
                                "Refusing to use symlinked catalog cache lock",
                            ));
                        }
                        if let Ok(modified) = meta.modified() {
                            if modified
                                .elapsed()
                                .is_ok_and(|age| age > Duration::from_secs(30))
                            {
                                let _ = fs::remove_file(&lock_path);
                                continue;
                            }
                        }
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(e) => return Err(e),
            }
        }
        if _lock_guard.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "Timed out acquiring catalog cache lock {}",
                    lock_path.display()
                ),
            ));
        }

        // Inside exclusive lock: read-merge-write so concurrent processes NEVER lose records!
        let mut merged = Self::load_or_empty(path);
        merged.merge_from(self);
        merged.schema_version = Self::SCHEMA_VERSION;
        merged.records_sha256 = Self::compute_records_sha256(&merged.records);
        let bytes = serde_json::to_vec(&merged).map_err(io::Error::other)?;

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = std::process::id();

        let mut tmp_path = None;
        let mut tmp_file = None;
        for _ in 0..16 {
            let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let cand = path.with_file_name(format!(".{base_name}.tmp.{pid}.{nanos}.{seq}"));
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&cand)
            {
                Ok(f) => {
                    tmp_path = Some(cand);
                    tmp_file = Some(f);
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        let (Some(tmp_path), Some(mut file)) = (tmp_path, tmp_file) else {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Failed to allocate exclusive temporary file for catalog cache",
            ));
        };

        let write_res = (|| -> io::Result<()> {
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp_path, path)?;
            Ok(())
        })();
        if write_res.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        write_res
    }

    /// Exact coordinate-center lookup (`to_bits()` equality) so shifted queries (even 1 mas!)
    /// NEVER overwrite or alias another query center's cached search cone!
    fn find_exact_idx(&self, ra: f64, dec: f64) -> Option<usize> {
        let ra_bits = ra.to_bits();
        let dec_bits = dec.to_bits();
        self.records
            .iter()
            .position(|r| r.ra_deg.to_bits() == ra_bits && r.dec_deg.to_bits() == dec_bits)
    }

    fn get_or_insert_mut(&mut self, ra: f64, dec: f64) -> &mut CatalogCacheRecord {
        if let Some(idx) = self.find_exact_idx(ra, dec) {
            return &mut self.records[idx];
        }
        self.records.push(CatalogCacheRecord {
            ra_deg: ra,
            dec_deg: dec,
            obs_epoch_yr: 0.0,
            gaia_radius_arcsec: 0.0,
            gaia_checked: false,
            gaia: None,
            vsx_radius_arcsec: 0.0,
            vsx_checked: false,
            vsx: None,
            two_mass_radius_arcsec: 0.0,
            two_mass_checked: false,
            two_mass: None,
            exo_radius_arcsec: 0.0,
            exo_checked: false,
            exoplanet: None,
        });
        let last = self.records.len() - 1;
        &mut self.records[last]
    }

    pub fn lookup_gaia(
        &self,
        ra: f64,
        dec: f64,
        radius_arcsec: f64,
        obs_epoch_yr: f64,
    ) -> Option<Option<GaiaMatch>> {
        let rec = &self.records[self.find_exact_idx(ra, dec)?];
        if !rec.gaia_checked
            || rec.gaia_radius_arcsec + 1e-6 < radius_arcsec
            || (rec.obs_epoch_yr - obs_epoch_yr).abs() > Self::EPOCH_TOL_YR
        {
            return None;
        }
        match &rec.gaia {
            None => Some(None),
            Some(g) => {
                let (ra_ep, dec_ep) = propagate_gaia_position(g, obs_epoch_yr);
                let sep = angular_sep_arcsec(ra, dec, ra_ep, dec_ep);
                if sep <= radius_arcsec {
                    let mut out = g.clone();
                    out.sep_arcsec = (sep * 1000.0).round() / 1000.0;
                    Some(Some(out))
                } else {
                    Some(None)
                }
            }
        }
    }

    pub fn lookup_vsx(&self, ra: f64, dec: f64, radius_arcsec: f64) -> Option<Option<VsxMatch>> {
        let rec = &self.records[self.find_exact_idx(ra, dec)?];
        if !rec.vsx_checked || rec.vsx_radius_arcsec + 1e-6 < radius_arcsec {
            return None;
        }
        match &rec.vsx {
            None => Some(None),
            Some(v) => {
                if v.sep_arcsec <= radius_arcsec {
                    Some(Some(v.clone()))
                } else {
                    Some(None)
                }
            }
        }
    }

    pub fn lookup_2mass(
        &self,
        ra: f64,
        dec: f64,
        radius_arcsec: f64,
    ) -> Option<Option<TwoMassMatch>> {
        let rec = &self.records[self.find_exact_idx(ra, dec)?];
        if !rec.two_mass_checked || rec.two_mass_radius_arcsec + 1e-6 < radius_arcsec {
            return None;
        }
        match &rec.two_mass {
            None => Some(None),
            Some(tm) => {
                let sep = angular_sep_arcsec(ra, dec, tm.ra_deg, tm.dec_deg);
                if sep <= radius_arcsec {
                    let mut out = tm.clone();
                    out.sep_arcsec = (sep * 1000.0).round() / 1000.0;
                    Some(Some(out))
                } else {
                    Some(None)
                }
            }
        }
    }

    pub fn lookup_exoplanet(
        &self,
        ra: f64,
        dec: f64,
        radius_arcsec: f64,
    ) -> Option<Option<ConfirmedExoplanetMatch>> {
        let rec = &self.records[self.find_exact_idx(ra, dec)?];
        if !rec.exo_checked || rec.exo_radius_arcsec + 1e-6 < radius_arcsec {
            return None;
        }
        match &rec.exoplanet {
            None => Some(None),
            Some(exo) => {
                let sep = angular_sep_arcsec(ra, dec, exo.ra_deg, exo.dec_deg);
                if sep <= radius_arcsec {
                    let mut out = exo.clone();
                    out.sep_arcsec = (sep * 1000.0).round() / 1000.0;
                    Some(Some(out))
                } else {
                    Some(None)
                }
            }
        }
    }

    pub fn record_gaia(
        &mut self,
        ra: f64,
        dec: f64,
        radius_arcsec: f64,
        obs_epoch_yr: f64,
        val: Option<GaiaMatch>,
    ) {
        let rec = self.get_or_insert_mut(ra, dec);
        if !rec.gaia_checked
            || radius_arcsec >= rec.gaia_radius_arcsec
            || (rec.obs_epoch_yr - obs_epoch_yr).abs() > Self::EPOCH_TOL_YR
        {
            rec.gaia_checked = true;
            rec.gaia_radius_arcsec = radius_arcsec;
            rec.obs_epoch_yr = obs_epoch_yr;
            rec.gaia = val;
        }
    }

    pub fn record_vsx(&mut self, ra: f64, dec: f64, radius_arcsec: f64, val: Option<VsxMatch>) {
        let rec = self.get_or_insert_mut(ra, dec);
        if !rec.vsx_checked || radius_arcsec >= rec.vsx_radius_arcsec {
            rec.vsx_checked = true;
            rec.vsx_radius_arcsec = radius_arcsec;
            rec.vsx = val;
        }
    }

    pub fn record_2mass(
        &mut self,
        ra: f64,
        dec: f64,
        radius_arcsec: f64,
        val: Option<TwoMassMatch>,
    ) {
        let rec = self.get_or_insert_mut(ra, dec);
        if !rec.two_mass_checked || radius_arcsec >= rec.two_mass_radius_arcsec {
            rec.two_mass_checked = true;
            rec.two_mass_radius_arcsec = radius_arcsec;
            rec.two_mass = val;
        }
    }

    pub fn record_exoplanet(
        &mut self,
        ra: f64,
        dec: f64,
        radius_arcsec: f64,
        val: Option<ConfirmedExoplanetMatch>,
    ) {
        let rec = self.get_or_insert_mut(ra, dec);
        if !rec.exo_checked || radius_arcsec >= rec.exo_radius_arcsec {
            rec.exo_checked = true;
            rec.exo_radius_arcsec = radius_arcsec;
            rec.exoplanet = val;
        }
    }

    /// Validates full internal consistency of a `CandidateRegistry` before seeding any entry:
    /// rejects legacy, stale, skipped, or tampered/inconsistent registries (e.g. removed `gaiaDr3`
    /// while `gaiaMatched` or `hostClassification`/`noveltyStatus` disagrees!).
    pub fn seed_from_registry(
        &mut self,
        reg: &CandidateRegistry,
        expected_catalog_digest: &str,
        expected_snapshot_digest: &str,
        obs_epoch_yr: f64,
    ) {
        if reg.schema_version != 2
            || expected_catalog_digest.is_empty()
            || expected_snapshot_digest.is_empty()
            || reg.catalog_digest != expected_catalog_digest
            || reg.snapshot_digest != expected_snapshot_digest
            || !reg.search_radius_arcsec.is_finite()
            || reg.search_radius_arcsec < 0.1
            || reg.catalog_errors > 0
            || reg.total_checked != reg.entries.len()
        {
            return;
        }
        let actual_gaia_matched = reg.entries.iter().filter(|e| e.gaia_dr3.is_some()).count();
        let actual_known_vars = reg
            .entries
            .iter()
            .filter(|e| e.novelty_status == "KNOWN_VARIABLE")
            .count();
        let actual_confirmed_exo = reg
            .entries
            .iter()
            .filter(|e| e.novelty_status == "CONFIRMED_EXOPLANET_REDETECTED")
            .count();
        let actual_novel = reg
            .entries
            .iter()
            .filter(|e| e.novelty_status == "NOVEL_CANDIDATE")
            .count();
        if actual_gaia_matched != reg.gaia_matched
            || actual_known_vars != reg.known_variables
            || actual_confirmed_exo != reg.confirmed_exoplanets
            || actual_novel != reg.novel_candidates
        {
            return;
        }

        let r = reg.search_radius_arcsec;
        let gaia_reg_trusted =
            reg.gaia_checked && !reg.gaia_provider.is_empty() && reg.gaia_provider != "skipped";
        let vsx_reg_trusted = reg.vsx_checked;
        let exo_reg_trusted = reg.nasa_exoplanet_checked;

        for e in &reg.entries {
            if !e.ra_deg.is_finite() || !e.dec_deg.is_finite() {
                continue;
            }
            let entry_unverified = e.novelty_status == "UNVERIFIED_CATALOG_ERROR"
                || e.novelty_status == "UNVERIFIED_CATALOG_SKIPPED";
            if entry_unverified {
                continue;
            }
            // Verify entry-level host classification & novelty status agree with its stored matches
            if gaia_reg_trusted && e.host_classification != classify_host_star(e.gaia_dr3.as_ref())
            {
                continue;
            }
            if gaia_reg_trusted && vsx_reg_trusted {
                let expected_nov = classify_novelty_with_exoplanet(
                    &e.vetting_status,
                    e.gaia_dr3.as_ref(),
                    e.vsx.as_ref(),
                    e.confirmed_exoplanet.as_ref(),
                );
                if e.novelty_status != expected_nov {
                    continue;
                }
            }
            if gaia_reg_trusted {
                self.record_gaia(e.ra_deg, e.dec_deg, r, obs_epoch_yr, e.gaia_dr3.clone());
            }
            if vsx_reg_trusted {
                self.record_vsx(e.ra_deg, e.dec_deg, r.max(2.5), e.vsx.clone());
            }
            if exo_reg_trusted {
                self.record_exoplanet(
                    e.ra_deg,
                    e.dec_deg,
                    r.max(3.0),
                    e.confirmed_exoplanet.clone(),
                );
            }
        }
    }
}

/// Closest confirmed exoplanet match from NASA Exoplanet Archive (`pscomppars`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmedExoplanetMatch {
    pub name: String,
    pub host_name: String,
    pub sep_arcsec: f64,
    pub ra_deg: f64,
    pub dec_deg: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discovery_method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discovery_year: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period_days: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radius_earth: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mass_earth: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distance_pc: Option<f64>,
}

/// Closest Gaia DR3 catalog match within the search radius (with optional proper-motion propagation to Roman epoch).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GaiaMatch {
    pub source_id: String,
    pub sep_arcsec: f64,
    pub ra_deg: f64,
    pub dec_deg: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pmra_mas_yr: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pmdec_mas_yr: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub g_mag: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bp_rp: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parallax_mas: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parallax_err_mas: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub teff_k: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logg: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distance_pc: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phot_variable_flag: Option<String>,
}

/// Closest AAVSO VSX / OGLE known variable match within the search radius.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VsxMatch {
    pub name: String,
    pub var_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period_days: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_mag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_mag: Option<String>,
    pub sep_arcsec: f64,
}

/// Closest 2MASS Point Source Catalog (`II/246/out`) infrared counterpart.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwoMassMatch {
    pub designation: String,
    pub sep_arcsec: f64,
    pub ra_deg: f64,
    pub dec_deg: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub j_mag: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub h_mag: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub k_mag: Option<f64>,
}

/// 2D sky unit vectors, Galactic `(l, b)`, and (when Gaia distance is available) 3D Galactic Cartesian coordinates.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkyCoords3D {
    pub galactic_l_deg: f64,
    pub galactic_b_deg: f64,
    /// Unit direction vector `[x, y, z]` on the ICRS celestial sphere.
    pub unit_vec_icrs: [f64; 3],
    /// Unit direction vector `[x, y, z]` in Galactic Cartesian frame (`+X` GC, `+Y` rotation, `+Z` NGP).
    pub unit_vec_galactic: [f64; 3],
    /// Distance in parsecs when reliably measured by Gaia DR3 parallax (`SNR >= 3`) or GSP-Phot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distance_pc: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distance_err_pc: Option<f64>,
    /// Provenance of `distance_pc`: `gaia_parallax`, `gaia_gspphot`, `unavailable_low_snr_parallax`, or `unavailable_no_gaia_distance`.
    pub distance_source: String,
    /// Heliocentric Galactic 3D Cartesian coordinates `[X, Y, Z]` in parsecs (`+X` toward Galactic Center).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heliocentric_xyz_pc: Option<[f64; 3]>,
    /// Galactocentric 3D Cartesian coordinates `[X, Y, Z]` in parsecs (`R_sun = 8178 pc`, `Z_sun = +20.8 pc`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub galactocentric_xyz_pc: Option<[f64; 3]>,
}

/// Shareable, citable registry record for one Roman variable / transit / microlensing candidate.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateRegistryEntry {
    pub star_id: usize,
    /// Standardized IAU-style coordinate identifier (`RSA JHHMMSS.SS±DDMMSS.S`).
    #[serde(default)]
    pub candidate_id: String,
    pub j2000_coord: String,
    pub ra_deg: f64,
    pub dec_deg: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coords_3d: Option<SkyCoords3D>,
    pub classification: String,
    pub vetting_status: String,
    pub novelty_status: String,
    pub host_classification: String,
    pub median_ab_mag: f32,
    pub amplitude_mag: f32,
    pub von_neumann_eta: f32,
    pub event_centroid_shift_px: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bls_depth_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bls_snr: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gaia_dr3: Option<GaiaMatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub two_mass: Option<TwoMassMatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vsx: Option<VsxMatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_exoplanet: Option<ConfirmedExoplanetMatch>,
}

/// Complete shareable candidate registry bound to an archive snapshot digest.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateRegistry {
    pub schema_version: u32,
    pub archive_dir: String,
    pub catalog_digest: String,
    pub snapshot_digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detector: Option<String>,
    pub search_radius_arcsec: f64,
    pub gaia_provider: String,
    #[serde(default)]
    pub gaia_checked: bool,
    #[serde(default)]
    pub vsx_checked: bool,
    #[serde(default)]
    pub nasa_exoplanet_checked: bool,
    pub total_checked: usize,
    pub gaia_matched: usize,
    #[serde(default)]
    pub confirmed_exoplanets: usize,
    pub known_variables: usize,
    pub novel_candidates: usize,
    pub catalog_errors: usize,
    pub entries: Vec<CandidateRegistryEntry>,
}

/// Cross-matches top Proof Packet candidates from a condensed `RomanArchive` against
/// ESA Gaia DR3 TAP and AAVSO VSX (via CDS VizieR) and writes `analysis/candidate_registry.json`.
pub fn crossmatch_archive(
    archive: &RomanArchive,
    cfg: &CrossmatchConfig,
) -> io::Result<CandidateRegistry> {
    let manifest = archive.load_manifest()?;
    let packets_path = archive.analysis_dir().join("proof_packets.json");
    if !packets_path.exists() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "No proof_packets.json found at {} (run `reanalyze` first)",
                packets_path.display()
            ),
        ));
    }
    let packets: Vec<ProofPacket> =
        serde_json::from_slice(&fs::read(&packets_path)?).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("proof_packets.json: {e}"),
            )
        })?;

    let targets: Vec<&ProofPacket> = packets
        .iter()
        .filter(|p| p.ra_deg.is_some() && p.dec_deg.is_some())
        .take(cfg.limit.max(1))
        .collect();

    if targets.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "No Proof Packets contain ICRS (raDeg, decDeg) coordinates to cross-match",
        ));
    }

    let coords: Vec<(f64, f64)> = targets
        .iter()
        .map(|p| (p.ra_deg.unwrap(), p.dec_deg.unwrap()))
        .collect();

    let obs_epoch_yr = manifest
        .epochs
        .first()
        .and_then(|e| parse_epoch_year(&e.start_time))
        .unwrap_or(2026.75);

    // Load strictly from the SHA-256-verified persistent local coordinate cache (never trusting
    // unsigned/tamperable `candidate_registry.json` files on disk!).
    let mut cache = cfg
        .cache_path
        .as_deref()
        .map(CatalogLookupCache::load_or_empty)
        .unwrap_or_else(|| CatalogLookupCache {
            schema_version: CatalogLookupCache::SCHEMA_VERSION,
            records_sha256: String::new(),
            records: Vec::new(),
        });
    let mut cache_dirty = false;

    // 1. Batch-query ESA Gaia DR3 TAP ONLY for targets not already in the local cache!
    //    Tracks success per 15-star chunk so a later chunk failure never discards earlier matches.
    let uncached_gaia_indices: Vec<usize> = if cfg.query_gaia {
        coords
            .iter()
            .enumerate()
            .filter(|&(_, &(ra, dec))| {
                cache
                    .lookup_gaia(ra, dec, cfg.radius_arcsec, obs_epoch_yr)
                    .is_none()
            })
            .map(|(i, _)| i)
            .collect()
    } else {
        Vec::new()
    };

    let mut gaia_pool: Vec<GaiaMatch> = Vec::new();
    let mut gaia_tap_chunk_ok = vec![false; targets.len()];
    let mut gaia_provider = if !cfg.query_gaia {
        "skipped".to_string()
    } else if uncached_gaia_indices.is_empty() {
        "local_catalog_cache".to_string()
    } else {
        "esa_gaia_tap".to_string()
    };
    let mut use_vizier_gaia_fallback = false;
    if cfg.query_gaia && !uncached_gaia_indices.is_empty() {
        let tap_radius = cfg.radius_arcsec + 2.5;
        for chunk_idx in uncached_gaia_indices.chunks(15) {
            let chunk_coords: Vec<(f64, f64)> = chunk_idx.iter().map(|&i| coords[i]).collect();
            match query_gaia_dr3_batch(&chunk_coords, tap_radius) {
                Ok(mut rows) => {
                    gaia_pool.append(&mut rows);
                    for &i in chunk_idx {
                        gaia_tap_chunk_ok[i] = true;
                    }
                }
                Err(e) => {
                    eprintln!(
                        "Note: ESA Gaia DR3 TAP unavailable ({e}); falling back to VizieR Gaia DR3 (I/355/gaiadr3)..."
                    );
                    use_vizier_gaia_fallback = true;
                    gaia_provider = "vizier_cfa_gaiadr3".to_string();
                    break;
                }
            }
        }
    }

    // 1b. Batch-query NASA Exoplanet Archive (`pscomppars`) ONLY for uncached coordinates,
    //     tracking success per 15-star chunk so partial batch failures NEVER discard earlier matches!
    let exo_radius = cfg.radius_arcsec.max(3.0);
    let uncached_exo_indices: Vec<usize> = if cfg.query_nasa_exoplanets {
        coords
            .iter()
            .enumerate()
            .filter(|&(_, &(ra, dec))| cache.lookup_exoplanet(ra, dec, exo_radius).is_none())
            .map(|(i, _)| i)
            .collect()
    } else {
        Vec::new()
    };
    let mut exoplanet_pool: Vec<ConfirmedExoplanetMatch> = Vec::new();
    let mut exo_batch_ok = vec![false; targets.len()];
    let mut nasa_exoplanet_checked = cfg.query_nasa_exoplanets && uncached_exo_indices.is_empty();
    if cfg.query_nasa_exoplanets && !uncached_exo_indices.is_empty() {
        let mut all_ok = true;
        for chunk_idx in uncached_exo_indices.chunks(15) {
            let chunk_coords: Vec<(f64, f64)> = chunk_idx.iter().map(|&i| coords[i]).collect();
            match query_nasa_exoplanets_batch(&chunk_coords, exo_radius) {
                Ok(mut rows) => {
                    exoplanet_pool.append(&mut rows);
                    for &i in chunk_idx {
                        exo_batch_ok[i] = true;
                    }
                }
                Err(e) => {
                    eprintln!("Warning: NASA Exoplanet Archive TAP query failed ({e})");
                    all_ok = false;
                }
            }
        }
        nasa_exoplanet_checked = all_ok;
    }

    // 2. Match each candidate using local cache first + fast circuit-breaker on rate-limited catalogs.
    let mut entries = Vec::with_capacity(targets.len());
    let mut gaia_matched = 0usize;
    let mut confirmed_exoplanets = 0usize;
    let mut known_variables = 0usize;
    let mut novel_candidates = 0usize;
    let mut catalog_errors = 0usize;
    let mut gaia_all_ok = cfg.query_gaia;
    let mut vsx_all_ok = cfg.query_vsx;
    let mut vizier_gaia_fails = 0usize;
    let mut vsx_fails = 0usize;
    let mut two_mass_fails = 0usize;

    for (idx, p) in targets.iter().enumerate() {
        let ra = p.ra_deg.unwrap();
        let dec = p.dec_deg.unwrap();

        let (gaia_match, gaia_ok) = if !cfg.query_gaia {
            (None, true)
        } else if let Some(cached) = cache.lookup_gaia(ra, dec, cfg.radius_arcsec, obs_epoch_yr) {
            (cached, true)
        } else if gaia_tap_chunk_ok[idx] {
            let hit =
                closest_gaia_match_at_epoch(&gaia_pool, ra, dec, cfg.radius_arcsec, obs_epoch_yr);
            cache.record_gaia(ra, dec, cfg.radius_arcsec, obs_epoch_yr, hit.clone());
            cache_dirty = true;
            (hit, true)
        } else if use_vizier_gaia_fallback {
            if vizier_gaia_fails >= 2 {
                (None, false)
            } else {
                if idx > 0 {
                    thread::sleep(Duration::from_millis(120));
                }
                match query_vizier_gaia_cone(ra, dec, cfg.radius_arcsec + 2.5) {
                    Ok(rows) => {
                        vizier_gaia_fails = 0;
                        let hit = closest_gaia_match_at_epoch(
                            &rows,
                            ra,
                            dec,
                            cfg.radius_arcsec,
                            obs_epoch_yr,
                        );
                        cache.record_gaia(ra, dec, cfg.radius_arcsec, obs_epoch_yr, hit.clone());
                        cache_dirty = true;
                        (hit, true)
                    }
                    Err(e) => {
                        vizier_gaia_fails += 1;
                        eprintln!(
                            "Warning: VizieR Gaia DR3 query failed for Star #{}: {e}",
                            p.star_id
                        );
                        (None, false)
                    }
                }
            }
        } else {
            (None, false)
        };
        if gaia_match.is_some() {
            gaia_matched += 1;
        }

        let two_mass_rad = cfg.radius_arcsec.max(2.0);
        let two_mass_match =
            if cfg.query_2mass && gaia_match.as_ref().is_none_or(|g| g.sep_arcsec > 0.5) {
                if let Some(cached) = cache.lookup_2mass(ra, dec, two_mass_rad) {
                    cached
                } else if two_mass_fails >= 2 {
                    None
                } else {
                    thread::sleep(Duration::from_millis(120));
                    match query_2mass_cone(ra, dec, two_mass_rad) {
                        Ok(tm) => {
                            two_mass_fails = 0;
                            cache.record_2mass(ra, dec, two_mass_rad, tm.clone());
                            cache_dirty = true;
                            tm
                        }
                        Err(e) => {
                            two_mass_fails += 1;
                            eprintln!("Warning: 2MASS query failed for Star #{}: {e}", p.star_id);
                            None
                        }
                    }
                }
            } else {
                None
            };

        let vsx_rad = cfg.radius_arcsec.max(2.5);
        let (vsx_match, vsx_ok) = if !cfg.query_vsx {
            (None, true)
        } else if let Some(cached) = cache.lookup_vsx(ra, dec, vsx_rad) {
            (cached, true)
        } else if vsx_fails >= 2 {
            (None, false)
        } else {
            if idx > 0 {
                thread::sleep(Duration::from_millis(150));
            }
            match query_vsx_cone(ra, dec, vsx_rad) {
                Ok(v) => {
                    vsx_fails = 0;
                    cache.record_vsx(ra, dec, vsx_rad, v.clone());
                    cache_dirty = true;
                    (v, true)
                }
                Err(e) => {
                    vsx_fails += 1;
                    eprintln!("Warning: VSX query failed for Star #{}: {e}", p.star_id);
                    (None, false)
                }
            }
        };

        let exo_match = if !cfg.query_nasa_exoplanets {
            None
        } else if let Some(cached) = cache.lookup_exoplanet(ra, dec, exo_radius) {
            cached
        } else if exo_batch_ok[idx] {
            let hit = closest_exoplanet_match(&exoplanet_pool, ra, dec, exo_radius);
            cache.record_exoplanet(ra, dec, exo_radius, hit.clone());
            cache_dirty = true;
            hit
        } else {
            None
        };

        if !gaia_ok {
            gaia_all_ok = false;
        }
        if !vsx_ok {
            vsx_all_ok = false;
        }
        if !gaia_ok || !vsx_ok {
            catalog_errors += 1;
        }

        let host_classification = if !cfg.query_gaia {
            "gaia_skipped".to_string()
        } else if !gaia_ok {
            "gaia_lookup_unavailable".to_string()
        } else {
            classify_host_star(gaia_match.as_ref())
        };
        // P0.6 FIX: Positional NASA Exoplanet Archive proximity alone NEVER constitutes confirmed planet recovery!
        let novelty_status = if !gaia_ok || !vsx_ok {
            "UNVERIFIED_CATALOG_ERROR".to_string()
        } else if (!cfg.query_gaia || !cfg.query_vsx)
            && gaia_match
                .as_ref()
                .is_none_or(|g| g.phot_variable_flag.as_deref() != Some("VARIABLE"))
            && vsx_match.is_none()
        {
            "UNVERIFIED_CATALOG_SKIPPED".to_string()
        } else {
            classify_novelty_with_exoplanet(
                &p.vetting_status,
                gaia_match.as_ref(),
                vsx_match.as_ref(),
                exo_match.as_ref(),
            )
        };
        if novelty_status == "CONFIRMED_EXOPLANET_REDETECTED" {
            confirmed_exoplanets += 1;
        } else if novelty_status == "KNOWN_VARIABLE" {
            known_variables += 1;
        } else if novelty_status == "NOVEL_CANDIDATE" {
            novel_candidates += 1;
        }

        let (bls_depth_pct, bls_snr) = match p.planet_analysis.transit {
            Some(ref tr) => (
                Some((tr.depth * 100.0 * 1000.0).round() / 1000.0),
                Some(tr.bls_snr),
            ),
            None => (None, None),
        };

        let coords_3d = Some(compute_sky_coords_3d(ra, dec, gaia_match.as_ref()));

        entries.push(CandidateRegistryEntry {
            star_id: p.star_id,
            candidate_id: format_candidate_id(ra, dec),
            j2000_coord: format_sexagesimal_j2000(ra, dec),
            ra_deg: ra,
            dec_deg: dec,
            coords_3d,
            classification: p.classification.clone(),
            vetting_status: p.vetting_status.clone(),
            novelty_status,
            host_classification,
            median_ab_mag: p.median_ab_mag,
            amplitude_mag: p.amplitude_mag,
            von_neumann_eta: p.von_neumann_eta,
            event_centroid_shift_px: p.event_centroid_shift_px,
            bls_depth_pct,
            bls_snr,
            gaia_dr3: gaia_match,
            two_mass: two_mass_match,
            vsx: vsx_match,
            confirmed_exoplanet: exo_match,
        });
    }

    let registry = CandidateRegistry {
        schema_version: 2,
        archive_dir: archive.root().display().to_string(),
        catalog_digest: manifest.catalog_digest,
        snapshot_digest: manifest.snapshot_digest,
        filter: manifest.filter,
        detector: manifest.detector,
        search_radius_arcsec: cfg.radius_arcsec,
        gaia_provider,
        gaia_checked: gaia_all_ok,
        vsx_checked: vsx_all_ok,
        nasa_exoplanet_checked,
        total_checked: entries.len(),
        gaia_matched,
        confirmed_exoplanets,
        known_variables,
        novel_candidates,
        catalog_errors,
        entries,
    };

    if cache_dirty {
        if let Some(ref cache_path) = cfg.cache_path {
            if let Err(e) = cache.save_atomic(cache_path) {
                eprintln!(
                    "Warning: failed to persist local catalog cache at {}: {e}",
                    cache_path.display()
                );
            }
        }
    }

    fs::write(
        archive.analysis_dir().join("candidate_registry.json"),
        serde_json::to_string_pretty(&registry).unwrap(),
    )?;

    Ok(registry)
}

/// Writes a flat CSV registry suitable for GitHub discovery tables or AAVSO/ExoFOP upload prep.
pub fn write_registry_csv(path: &Path, reg: &CandidateRegistry) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut w = BufWriter::new(File::create(path)?);
    writeln!(
        w,
        "star_id,candidate_id,j2000,ra_deg,dec_deg,gal_l_deg,gal_b_deg,dist_pc,helio_x_pc,helio_y_pc,helio_z_pc,classification,vetting,novelty,host_type,ab_mag,amp_mag,eta,shift_px,bls_depth_pct,bls_snr,gaia_dr3_id,gaia_sep_arcsec,gaia_g_mag,gaia_teff_k,gaia_logg,gaia_dist_pc,gaia_var,twomass_id,twomass_k_mag,vsx_name,vsx_type,vsx_period_d,confirmed_exoplanet,exoplanet_method,exoplanet_period_d,exoplanet_rade"
    )?;
    for e in &reg.entries {
        let g = e.gaia_dr3.as_ref();
        let tm = e.two_mass.as_ref();
        let v = e.vsx.as_ref();
        let ex = e.confirmed_exoplanet.as_ref();
        let c3 = e.coords_3d.as_ref();
        let opt_f = |o: Option<f64>| o.map(|x| format!("{x:.4}")).unwrap_or_default();
        let xyz = c3.and_then(|c| c.heliocentric_xyz_pc);
        writeln!(
            w,
            "{},\"{}\",\"{}\",{:.7},{:.7},{},{},{},{},{},{},{},{},{},{},{:.2},{:.3},{:.2},{:.3},{},{},{},{},{},{},{},{},{},\"{}\",{},\"{}\",{},{},\"{}\",\"{}\",{},{}",
            e.star_id,
            e.candidate_id,
            e.j2000_coord,
            e.ra_deg,
            e.dec_deg,
            opt_f(c3.map(|c| c.galactic_l_deg)),
            opt_f(c3.map(|c| c.galactic_b_deg)),
            opt_f(c3.and_then(|c| c.distance_pc)),
            opt_f(xyz.map(|p| p[0])),
            opt_f(xyz.map(|p| p[1])),
            opt_f(xyz.map(|p| p[2])),
            e.classification,
            e.vetting_status,
            e.novelty_status,
            e.host_classification,
            e.median_ab_mag,
            e.amplitude_mag,
            e.von_neumann_eta,
            e.event_centroid_shift_px,
            opt_f(e.bls_depth_pct),
            opt_f(e.bls_snr),
            g.map(|x| x.source_id.as_str()).unwrap_or(""),
            g.map(|x| format!("{:.3}", x.sep_arcsec)).unwrap_or_default(),
            opt_f(g.and_then(|x| x.g_mag)),
            opt_f(g.and_then(|x| x.teff_k)),
            opt_f(g.and_then(|x| x.logg)),
            opt_f(g.and_then(|x| x.distance_pc)),
            g.and_then(|x| x.phot_variable_flag.as_deref()).unwrap_or(""),
            tm.map(|x| x.designation.as_str()).unwrap_or(""),
            opt_f(tm.and_then(|x| x.k_mag)),
            v.map(|x| x.name.as_str()).unwrap_or(""),
            v.map(|x| x.var_type.as_str()).unwrap_or(""),
            opt_f(v.and_then(|x| x.period_days)),
            ex.map(|x| x.name.as_str()).unwrap_or(""),
            ex.and_then(|x| x.discovery_method.as_deref()).unwrap_or(""),
            opt_f(ex.and_then(|x| x.period_days)),
            opt_f(ex.and_then(|x| x.radius_earth)),
        )?;
    }
    w.flush()
}

/// Formats an IAU-style coordinate-based survey designation (`RSA JHHMMSS.SS±DDMMSS.S`).
pub fn format_candidate_id(ra_deg: f64, dec_deg: f64) -> String {
    let ra_norm = ra_deg.rem_euclid(360.0);
    let ra_h_tot = ra_norm / 15.0;
    let rh = ra_h_tot.floor() as u32;
    let rm_tot = (ra_h_tot - rh as f64) * 60.0;
    let rm = rm_tot.floor() as u32;
    let rs = (rm_tot - rm as f64) * 60.0;

    let sign = if dec_deg < 0.0 { '-' } else { '+' };
    let dec_abs = dec_deg.abs();
    let dd = dec_abs.floor() as u32;
    let dm_tot = (dec_abs - dd as f64) * 60.0;
    let dm = dm_tot.floor() as u32;
    let ds = (dm_tot - dm as f64) * 60.0;

    format!("RSA J{rh:02}{rm:02}{rs:05.2}{sign}{dd:02}{dm:02}{ds:04.1}")
}

/// Converts ICRS `(ra_deg, dec_deg)` into Galactic `(l_deg, b_deg)`, unit direction vectors,
/// and 3D Heliocentric & Galactocentric Cartesian coordinates `[X, Y, Z]` (pc) when Gaia provides
/// a reliable parallax (`SNR >= 3`) or GSP-Phot distance.
pub fn compute_sky_coords_3d(ra_deg: f64, dec_deg: f64, gaia: Option<&GaiaMatch>) -> SkyCoords3D {
    // Official Hipparcos / Gaia DR3 ICRS-to-Galactic orthogonal rotation matrix.
    const R_GAL: [[f64; 3]; 3] = [
        [
            -0.0548755604162154,
            -0.873_437_090_234_885,
            -0.4838350155487132,
        ],
        [
            0.4941094278755837,
            -0.4448296299600112,
            0.746_982_244_497_219,
        ],
        [-0.8676661490190047, -0.1980763734312015, 0.4559837761750669],
    ];
    // GRAVITY Collaboration (2019) R_0 = 8178 pc; Bennett & Bovy (2019) Z_sun = +20.8 pc.
    const R_SUN_PC: f64 = 8178.0;
    const Z_SUN_PC: f64 = 20.8;

    let ra = ra_deg.to_radians();
    let dec = dec_deg.to_radians();
    let u_icrs = [dec.cos() * ra.cos(), dec.cos() * ra.sin(), dec.sin()];
    let u_gal = [
        R_GAL[0][0] * u_icrs[0] + R_GAL[0][1] * u_icrs[1] + R_GAL[0][2] * u_icrs[2],
        R_GAL[1][0] * u_icrs[0] + R_GAL[1][1] * u_icrs[1] + R_GAL[1][2] * u_icrs[2],
        R_GAL[2][0] * u_icrs[0] + R_GAL[2][1] * u_icrs[1] + R_GAL[2][2] * u_icrs[2],
    ];
    let l_deg = u_gal[1].atan2(u_gal[0]).to_degrees().rem_euclid(360.0);
    let b_deg = u_gal[2].clamp(-1.0, 1.0).asin().to_degrees();

    let (distance_pc, distance_err_pc, distance_source) = match gaia {
        Some(g) if g.sep_arcsec <= 0.5 => {
            if let (Some(plx), Some(plx_err)) = (g.parallax_mas, g.parallax_err_mas) {
                if plx > 0.0 && plx_err > 0.0 && (plx / plx_err) >= 3.0 {
                    let d = 1000.0 / plx;
                    let d_err = d * (plx_err / plx);
                    (
                        Some((d * 10.0).round() / 10.0),
                        Some((d_err * 10.0).round() / 10.0),
                        "gaia_parallax".to_string(),
                    )
                } else if let Some(d_gsp) = g.distance_pc.filter(|&d| d > 0.0) {
                    (
                        Some((d_gsp * 10.0).round() / 10.0),
                        None,
                        "gaia_gspphot".to_string(),
                    )
                } else {
                    (None, None, "unavailable_low_snr_parallax".to_string())
                }
            } else if let Some(d_gsp) = g.distance_pc.filter(|&d| d > 0.0) {
                (
                    Some((d_gsp * 10.0).round() / 10.0),
                    None,
                    "gaia_gspphot".to_string(),
                )
            } else {
                (None, None, "unavailable_no_gaia_distance".to_string())
            }
        }
        _ => (None, None, "unavailable_no_gaia_distance".to_string()),
    };

    let (heliocentric_xyz_pc, galactocentric_xyz_pc) = match distance_pc {
        Some(d) => {
            let hx = (d * u_gal[0] * 10.0).round() / 10.0;
            let hy = (d * u_gal[1] * 10.0).round() / 10.0;
            let hz = (d * u_gal[2] * 10.0).round() / 10.0;
            let gx = ((hx - R_SUN_PC) * 10.0).round() / 10.0;
            let gy = hy;
            let gz = ((hz + Z_SUN_PC) * 10.0).round() / 10.0;
            (Some([hx, hy, hz]), Some([gx, gy, gz]))
        }
        None => (None, None),
    };

    let round6 = |v: f64| (v * 1e6).round() / 1e6;
    SkyCoords3D {
        galactic_l_deg: (l_deg * 1e5).round() / 1e5,
        galactic_b_deg: (b_deg * 1e5).round() / 1e5,
        unit_vec_icrs: [round6(u_icrs[0]), round6(u_icrs[1]), round6(u_icrs[2])],
        unit_vec_galactic: [round6(u_gal[0]), round6(u_gal[1]), round6(u_gal[2])],
        distance_pc,
        distance_err_pc,
        distance_source,
        heliocentric_xyz_pc,
        galactocentric_xyz_pc,
    }
}

/// Parses sky coordinates from decimal (`80.5077 -69.5418`), sexagesimal (`05h22m01.85s -69d32m30.6s`),
/// or J2000 coordinate designations (`RSA J052201.85-693230.6`, `2MASS J17541796-2841124`).
pub fn parse_coordinate_query(raw: &str) -> Option<(f64, f64)> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }

    // 1. Compact J-designation: `RSA J052201.85-693230.6`, `2MASS J17541796-2841124`, or `J...`
    let after_j = if let Some(rest) = s.strip_prefix("RSA J").or_else(|| s.strip_prefix("rsa j")) {
        Some(rest.trim())
    } else if let Some(rest) = s
        .strip_prefix("2MASS J")
        .or_else(|| s.strip_prefix("2mass j"))
    {
        Some(rest.trim())
    } else if (s.starts_with('J') || s.starts_with('j')) && s.len() >= 14 {
        Some(&s[1..])
    } else {
        None
    };
    if let Some(jstr) = after_j {
        if let Some(sign_pos) = jstr.find(['+', '-']) {
            let ra_part = &jstr[..sign_pos];
            let dec_part = &jstr[sign_pos..];
            if ra_part.len() >= 6 && dec_part.len() >= 7 {
                let rh: f64 = ra_part[0..2].parse().ok()?;
                let rm: f64 = ra_part[2..4].parse().ok()?;
                let rs: f64 = if ra_part.contains('.') {
                    ra_part[4..].parse().ok()?
                } else if ra_part.len() == 8 {
                    // 2MASS `HHMMSSss` (hundredths of a second)
                    ra_part[4..8].parse::<f64>().ok()? / 100.0
                } else {
                    ra_part[4..].parse().ok()?
                };
                let sign = if dec_part.starts_with('-') { -1.0 } else { 1.0 };
                let d = &dec_part[1..];
                let dd: f64 = d[0..2].parse().ok()?;
                let dm: f64 = d[2..4].parse().ok()?;
                let ds: f64 = if d.contains('.') {
                    d[4..].parse().ok()?
                } else if d.len() == 7 {
                    // 2MASS `DDMMSSs` (tenths of an arcsecond)
                    d[4..7].parse::<f64>().ok()? / 10.0
                } else {
                    d[4..].parse().ok()?
                };
                let ra_deg = (rh + rm / 60.0 + rs / 3600.0) * 15.0;
                let dec_deg = sign * (dd + dm / 60.0 + ds / 3600.0);
                if (0.0..=360.0).contains(&ra_deg) && (-90.0..=90.0).contains(&dec_deg) {
                    return Some((ra_deg, dec_deg));
                }
            }
        }
    }

    // 2. Two-token decimal or sexagesimal (`05h22m01.85s -69d32m30.6s`, `05:22:01.85 -69:32:30.6`, `80.5077, -69.5418`)
    let cleaned = s.replace(',', " ");
    let parts: Vec<&str> = cleaned.split_whitespace().collect();
    if parts.len() == 2 {
        if let (Ok(ra), Ok(dec)) = (parts[0].parse::<f64>(), parts[1].parse::<f64>()) {
            if (0.0..=360.0).contains(&ra) && (-90.0..=90.0).contains(&dec) {
                return Some((ra, dec));
            }
        }
        if let (Some(ra), Some(dec)) = (
            parse_sexagesimal_hms(parts[0]),
            parse_sexagesimal_dms(parts[1]),
        ) {
            return Some((ra, dec));
        }
    }
    None
}

fn parse_sexagesimal_hms(tok: &str) -> Option<f64> {
    let low = tok.to_ascii_lowercase();
    let cleaned = low
        .replace(['h', 'm', 's'], ":")
        .trim_end_matches(':')
        .to_string();
    let p: Vec<&str> = cleaned.split(':').filter(|x| !x.is_empty()).collect();
    if p.len() != 3 {
        return None;
    }
    let h: f64 = p[0].parse().ok()?;
    let m: f64 = p[1].parse().ok()?;
    let s: f64 = p[2].parse().ok()?;
    let deg = (h + m / 60.0 + s / 3600.0) * 15.0;
    (0.0..=360.0).contains(&deg).then_some(deg)
}

fn parse_sexagesimal_dms(tok: &str) -> Option<f64> {
    let low = tok.to_ascii_lowercase();
    let sign = if low.starts_with('-') { -1.0 } else { 1.0 };
    let unsigned = low.trim_start_matches(['+', '-']);
    let cleaned = unsigned
        .replace(['d', 'm', 's', '°', '\'', '"'], ":")
        .trim_end_matches(':')
        .to_string();
    let p: Vec<&str> = cleaned.split(':').filter(|x| !x.is_empty()).collect();
    if p.len() != 3 {
        return None;
    }
    let d: f64 = p[0].parse().ok()?;
    let m: f64 = p[1].parse().ok()?;
    let s: f64 = p[2].parse().ok()?;
    let deg = sign * (d + m / 60.0 + s / 3600.0);
    (-90.0..=90.0).contains(&deg).then_some(deg)
}

/// Formats ICRS `(ra_deg, dec_deg)` into standard astronomical J2000 sexagesimal notation
/// (`HHhMMmSS.SSs ±DDdMMmSS.S"`) used by AAVSO VSX, ExoFOP, and TNS.
pub fn format_sexagesimal_j2000(ra_deg: f64, dec_deg: f64) -> String {
    let ra_norm = ra_deg.rem_euclid(360.0);
    let ra_h_tot = ra_norm / 15.0;
    let rh = ra_h_tot.floor() as u32;
    let rm_tot = (ra_h_tot - rh as f64) * 60.0;
    let rm = rm_tot.floor() as u32;
    let rs = (rm_tot - rm as f64) * 60.0;

    let sign = if dec_deg < 0.0 { '-' } else { '+' };
    let dec_abs = dec_deg.abs();
    let dd = dec_abs.floor() as u32;
    let dm_tot = (dec_abs - dd as f64) * 60.0;
    let dm = dm_tot.floor() as u32;
    let ds = (dm_tot - dm as f64) * 60.0;

    format!("{rh:02}h{rm:02}m{rs:05.2}s {sign}{dd:02}d{dm:02}m{ds:04.1}s")
}

/// Computes great-circle angular separation in arcseconds between two ICRS points.
#[inline]
pub fn angular_sep_arcsec(ra1: f64, dec1: f64, ra2: f64, dec2: f64) -> f64 {
    let mut dra = ra1 - ra2;
    if dra > 180.0 {
        dra -= 360.0;
    } else if dra < -180.0 {
        dra += 360.0;
    }
    let cos_d = (0.5 * (dec1 + dec2)).to_radians().cos();
    (dra * cos_d).hypot(dec1 - dec2) * 3600.0
}

/// Classifies the candidate host star using Gaia DR3 surface gravity (`log g`), temperature, and match offset.
pub fn classify_host_star(gaia: Option<&GaiaMatch>) -> String {
    let Some(g) = gaia else {
        return "optical_dropout_ir_only".to_string();
    };
    if g.sep_arcsec > 0.5 {
        return "optical_dropout_nearby_gaia_neighbor".to_string();
    }
    if let Some(logg) = g.logg {
        if logg >= 4.1 {
            return "main_sequence_dwarf".to_string();
        }
        if logg < 3.5 {
            return "giant_or_supergiant".to_string();
        }
        return "subgiant".to_string();
    }
    if let Some(bprp) = g.bp_rp {
        if bprp < 0.25 {
            return "hot_blue_star".to_string();
        }
    }
    "faint_gaia_untyped".to_string()
}

/// Determines whether a candidate matches a confirmed exoplanet, a previously cataloged variable, or is potentially novel.
pub fn classify_novelty(
    vetting_status: &str,
    gaia: Option<&GaiaMatch>,
    vsx: Option<&VsxMatch>,
) -> String {
    classify_novelty_with_exoplanet(vetting_status, gaia, vsx, None)
}

pub fn classify_novelty_with_exoplanet(
    vetting_status: &str,
    gaia: Option<&GaiaMatch>,
    vsx: Option<&VsxMatch>,
    exoplanet: Option<&ConfirmedExoplanetMatch>,
) -> String {
    // P0.6 FIX: Positional proximity within 3" (27 WFI pixels in the crowded Bulge) only establishes
    // a nearby cataloged planet host (`KNOWN_PLANET_HOST_NEARBY`), NEVER independent planet recovery!
    if exoplanet.is_some_and(|e| e.sep_arcsec <= 3.0) {
        return "KNOWN_PLANET_HOST_NEARBY".to_string();
    }
    let vsx_hit = vsx.is_some_and(|v| v.sep_arcsec <= 1.5);
    let gaia_var = gaia.is_some_and(|g| {
        g.sep_arcsec <= 0.5
            && g.phot_variable_flag
                .as_deref()
                .is_some_and(|f| f.eq_ignore_ascii_case("VARIABLE"))
    });
    if vsx_hit || gaia_var {
        "KNOWN_VARIABLE".to_string()
    } else if vetting_status == "PASS" {
        "NOVEL_CANDIDATE".to_string()
    } else {
        "NEEDS_FOLLOWUP".to_string()
    }
}

fn parse_epoch_year(iso: &str) -> Option<f64> {
    let date = iso.split('T').next()?;
    let mut parts = date.split('-');
    let y: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1.0);
    let d: f64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1.0);
    Some(y + ((m - 1.0) * 30.4375 + (d - 1.0)) / 365.25)
}

/// Propagates a Gaia DR3 J2016.0 coordinate to `obs_epoch_yr` using `(pmra, pmdec)` when available.
pub fn propagate_gaia_position(g: &GaiaMatch, obs_epoch_yr: f64) -> (f64, f64) {
    let dt = (obs_epoch_yr - 2016.0).clamp(-30.0, 30.0);
    let cos_d = g.dec_deg.to_radians().cos().abs().max(0.05);
    let dra = g
        .pmra_mas_yr
        .map(|pm| (pm * dt) / (3_600_000.0 * cos_d))
        .unwrap_or(0.0);
    let ddec = g
        .pmdec_mas_yr
        .map(|pm| (pm * dt) / 3_600_000.0)
        .unwrap_or(0.0);
    (
        (g.ra_deg + dra).rem_euclid(360.0),
        (g.dec_deg + ddec).clamp(-90.0, 90.0),
    )
}

fn closest_exoplanet_match(
    pool: &[ConfirmedExoplanetMatch],
    ra: f64,
    dec: f64,
    max_arcsec: f64,
) -> Option<ConfirmedExoplanetMatch> {
    let mut best: Option<ConfirmedExoplanetMatch> = None;
    for row in pool {
        let sep = angular_sep_arcsec(ra, dec, row.ra_deg, row.dec_deg);
        if sep <= max_arcsec && best.as_ref().is_none_or(|b| sep < b.sep_arcsec) {
            let mut m = row.clone();
            m.sep_arcsec = (sep * 1000.0).round() / 1000.0;
            best = Some(m);
        }
    }
    best
}

/// Batch-queries the NASA Exoplanet Archive TAP (`pscomppars`) for any confirmed exoplanets
/// within `radius_arcsec` of the supplied ICRS `(ra, dec)` coordinates.
pub fn query_nasa_exoplanets_batch(
    coords: &[(f64, f64)],
    radius_arcsec: f64,
) -> io::Result<Vec<ConfirmedExoplanetMatch>> {
    if coords.is_empty() {
        return Ok(Vec::new());
    }
    let r_deg = radius_arcsec / 3600.0;
    let conds: Vec<String> = coords
        .iter()
        .map(|&(ra, dec)| {
            let cos_d = dec.to_radians().cos().abs().max(0.1);
            let dra = r_deg / cos_d;
            format!(
                "(ra BETWEEN {:.7} AND {:.7} AND dec BETWEEN {:.7} AND {:.7})",
                ra - dra,
                ra + dra,
                dec - r_deg,
                dec + r_deg
            )
        })
        .collect();
    let adql = format!(
        "SELECT pl_name, hostname, ra, dec, discoverymethod, disc_year, pl_orbper, pl_rade, pl_bmasse, sy_dist FROM pscomppars WHERE {}",
        conds.join(" OR ")
    );

    let mut last_err = io::Error::other("NASA Exoplanet Archive TAP request failed");
    for attempt in 0..2 {
        if attempt > 0 {
            thread::sleep(Duration::from_millis(600));
        }
        let out = Command::new("curl")
            .args([
                "-fsSL",
                "--connect-timeout",
                "5",
                "--max-time",
                "12",
                "--data-urlencode",
                "format=json",
                "--data-urlencode",
                &format!("query={adql}"),
                NASA_EXOPLANET_TAP_URL,
            ])
            .output()?;
        if out.status.success() {
            return parse_nasa_exoplanet_json(&out.stdout);
        }
        last_err = io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Err(last_err)
}

/// Parses a JSON array response from NASA Exoplanet Archive `pscomppars` TAP sync.
pub fn parse_nasa_exoplanet_json(bytes: &[u8]) -> io::Result<Vec<ConfirmedExoplanetMatch>> {
    let rows: Vec<serde_json::Value> = serde_json::from_slice(bytes)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("NASA TAP JSON: {e}")))?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(name) = row.get("pl_name").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(ra_deg) = row.get("ra").and_then(|v| v.as_f64()) else {
            continue;
        };
        let Some(dec_deg) = row.get("dec").and_then(|v| v.as_f64()) else {
            continue;
        };
        if !ra_deg.is_finite() || !dec_deg.is_finite() {
            continue;
        }
        let host_name = row
            .get("hostname")
            .and_then(|v| v.as_str())
            .unwrap_or(name)
            .to_string();
        let opt_f = |k: &str| {
            row.get(k)
                .and_then(|v| v.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| (x * 10000.0).round() / 10000.0)
        };
        out.push(ConfirmedExoplanetMatch {
            name: name.to_string(),
            host_name,
            sep_arcsec: 0.0,
            ra_deg,
            dec_deg,
            discovery_method: row
                .get("discoverymethod")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            discovery_year: row
                .get("disc_year")
                .and_then(|v| v.as_i64())
                .map(|y| y as i32),
            period_days: opt_f("pl_orbper"),
            radius_earth: opt_f("pl_rade"),
            mass_earth: opt_f("pl_bmasse"),
            distance_pc: opt_f("sy_dist"),
        });
    }
    Ok(out)
}

fn closest_gaia_match_at_epoch(
    pool: &[GaiaMatch],
    ra: f64,
    dec: f64,
    max_arcsec: f64,
    obs_epoch_yr: f64,
) -> Option<GaiaMatch> {
    let mut best: Option<GaiaMatch> = None;
    for row in pool {
        let (ra_p, dec_p) = propagate_gaia_position(row, obs_epoch_yr);
        let sep = angular_sep_arcsec(ra, dec, ra_p, dec_p);
        if sep <= max_arcsec && best.as_ref().is_none_or(|b| sep < b.sep_arcsec) {
            let mut m = row.clone();
            m.sep_arcsec = (sep * 1000.0).round() / 1000.0;
            best = Some(m);
        }
    }
    best
}

fn query_gaia_dr3_batch(coords: &[(f64, f64)], radius_arcsec: f64) -> io::Result<Vec<GaiaMatch>> {
    let r_deg = radius_arcsec / 3600.0;
    let conds: Vec<String> = coords
        .iter()
        .map(|&(ra, dec)| {
            format!(
                "1=CONTAINS(POINT('ICRS', ra, dec), CIRCLE('ICRS', {ra:.7}, {dec:.7}, {r_deg:.7}))"
            )
        })
        .collect();
    let adql = format!(
        "SELECT source_id, ra, dec, pmra, pmdec, phot_g_mean_mag, bp_rp, parallax, parallax_error, teff_gspphot, logg_gspphot, distance_gspphot, phot_variable_flag FROM gaiadr3.gaia_source WHERE {}",
        conds.join(" OR ")
    );

    let mut last_err = io::Error::other("ESA Gaia DR3 TAP request failed");
    for attempt in 0..2 {
        if attempt > 0 {
            thread::sleep(Duration::from_millis(800));
        }
        let out = Command::new("curl")
            .args([
                "-fsSL",
                "--connect-timeout",
                "5",
                "--max-time",
                "12",
                "--data-urlencode",
                "REQUEST=doQuery",
                "--data-urlencode",
                "LANG=ADQL",
                "--data-urlencode",
                "FORMAT=json",
                "--data-urlencode",
                &format!("QUERY={adql}"),
                ESA_GAIA_TAP_URL,
            ])
            .output()?;
        if out.status.success() {
            return parse_gaia_tap_json(&out.stdout);
        }
        last_err = io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Err(last_err)
}

/// Parses an ESA Gaia DR3 TAP `FORMAT=json` response into `Vec<GaiaMatch>`.
pub fn parse_gaia_tap_json(bytes: &[u8]) -> io::Result<Vec<GaiaMatch>> {
    let val: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("Gaia JSON: {e}")))?;
    let meta = val
        .get("metadata")
        .and_then(|v| v.as_array())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Missing Gaia metadata"))?;
    let cols: Vec<&str> = meta
        .iter()
        .map(|c| c.get("name").and_then(|n| n.as_str()).unwrap_or(""))
        .collect();
    let rows = val
        .get("data")
        .and_then(|v| v.as_array())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Missing Gaia data"))?;

    let col_idx = |name: &str| cols.iter().position(|&c| c.eq_ignore_ascii_case(name));
    let i_src = col_idx("source_id");
    let i_ra = col_idx("ra");
    let i_dec = col_idx("dec");
    let i_pmra = col_idx("pmra");
    let i_pmdec = col_idx("pmdec");
    let i_g = col_idx("phot_g_mean_mag");
    let i_bprp = col_idx("bp_rp");
    let i_plx = col_idx("parallax");
    let i_plx_e = col_idx("parallax_error");
    let i_teff = col_idx("teff_gspphot");
    let i_logg = col_idx("logg_gspphot");
    let i_dist = col_idx("distance_gspphot");
    let i_var = col_idx("phot_variable_flag");

    let get_f64 = |row: &[serde_json::Value], idx: Option<usize>| -> Option<f64> {
        row.get(idx?)?.as_f64().filter(|v| v.is_finite())
    };
    let get_str = |row: &[serde_json::Value], idx: Option<usize>| -> Option<String> {
        let v = row.get(idx?)?;
        if let Some(s) = v.as_str() {
            if !s.is_empty() {
                return Some(s.to_string());
            }
        } else if let Some(n) = v.as_u64() {
            return Some(n.to_string());
        } else if let Some(n) = v.as_i64() {
            return Some(n.to_string());
        }
        None
    };

    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let Some(arr) = r.as_array() else {
            continue;
        };
        let (Some(source_id), Some(ra_deg), Some(dec_deg)) =
            (get_str(arr, i_src), get_f64(arr, i_ra), get_f64(arr, i_dec))
        else {
            continue;
        };
        out.push(GaiaMatch {
            source_id,
            sep_arcsec: 0.0,
            ra_deg,
            dec_deg,
            pmra_mas_yr: get_f64(arr, i_pmra).map(|v| (v * 1000.0).round() / 1000.0),
            pmdec_mas_yr: get_f64(arr, i_pmdec).map(|v| (v * 1000.0).round() / 1000.0),
            g_mag: get_f64(arr, i_g).map(|v| (v * 1000.0).round() / 1000.0),
            bp_rp: get_f64(arr, i_bprp).map(|v| (v * 1000.0).round() / 1000.0),
            parallax_mas: get_f64(arr, i_plx).map(|v| (v * 1000.0).round() / 1000.0),
            parallax_err_mas: get_f64(arr, i_plx_e).map(|v| (v * 1000.0).round() / 1000.0),
            teff_k: get_f64(arr, i_teff).map(|v| (v * 10.0).round() / 10.0),
            logg: get_f64(arr, i_logg).map(|v| (v * 1000.0).round() / 1000.0),
            distance_pc: get_f64(arr, i_dist).map(|v| (v * 10.0).round() / 10.0),
            phot_variable_flag: get_str(arr, i_var),
        });
    }
    Ok(out)
}

/// Returns true when VizieR returns an HTTP 200 payload containing a backend DB outage banner,
/// an inline `#ERROR` / database-unavailable diagnostic, or a truncated response missing the
/// catalog `#Table` / `#Column` schema header.
pub fn is_vizier_backend_error(text: &str) -> bool {
    if text.contains("STDB_ERR")
        || text.contains("-- no connection")
        || text.contains("No server is available")
        || text.contains("#RESOURCE=\n")
        || text.contains("#RESOURCE=\r\n")
        || !(text.contains("#Table") || text.contains("#Column") || text.contains("DocumentRef:"))
    {
        return true;
    }
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            let lower = trimmed.to_ascii_lowercase();
            if lower.starts_with("#error")
                || lower.contains("# error")
                || lower.contains("error:")
                || lower.contains("database unavailable")
                || lower.contains("cannot connect")
                || lower.contains("quota exceeded")
                || lower.contains("fatal")
            {
                return true;
            }
        }
    }
    false
}

fn query_vizier_with_retry(args_without_url: &[String]) -> io::Result<String> {
    use std::sync::atomic::Ordering;
    let start_idx = VIZIER_PREFERRED_MIRROR.load(Ordering::Relaxed) % VIZIER_MIRROR_URLS.len();
    let mut last_err = io::Error::other("VizieR request failed across all mirrors");
    for offset in 0..VIZIER_MIRROR_URLS.len() {
        let idx = (start_idx + offset) % VIZIER_MIRROR_URLS.len();
        let url = VIZIER_MIRROR_URLS[idx];
        let mut full_args = Vec::with_capacity(args_without_url.len() + 3);
        full_args.push("--max-redirs".to_string());
        full_args.push("3".to_string());
        full_args.extend_from_slice(args_without_url);
        full_args.push(url.to_string());
        let out = Command::new("curl").args(&full_args).output()?;
        if !out.status.success() {
            last_err = io::Error::other(format!(
                "{url}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
            continue;
        }
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        if !is_vizier_backend_error(&text) {
            VIZIER_PREFERRED_MIRROR.store(idx, Ordering::Relaxed);
            return Ok(text);
        }
        last_err = io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{url}: VizieR backend transiently unavailable (STDB_ERR / rate limit)"),
        );
    }
    Err(last_err)
}

fn query_vizier_gaia_cone(ra: f64, dec: f64, radius_arcsec: f64) -> io::Result<Vec<GaiaMatch>> {
    let args = vec![
        "-fsSL".to_string(),
        "--connect-timeout".to_string(),
        "5".to_string(),
        "--max-time".to_string(),
        "10".to_string(),
        "-G".to_string(),
        "--data-urlencode".to_string(),
        "-source=I/355/gaiadr3".to_string(),
        "--data-urlencode".to_string(),
        format!("-c={ra:.6} {dec:+.6}"),
        "--data-urlencode".to_string(),
        format!("-c.rs={radius_arcsec:.2}"),
        "--data-urlencode".to_string(),
        "-out=Source,RA_ICRS,DE_ICRS,pmRA,pmDE,Gmag,BP-RP,Plx,e_Plx,Teff,logg,Dist,VarFlag,_r"
            .to_string(),
        "--data-urlencode".to_string(),
        "-out.max=5".to_string(),
    ];
    let text = query_vizier_with_retry(&args)?;
    Ok(parse_vizier_gaia_tsv(&text))
}

/// Parses a CDS VizieR `asu-tsv` response for `I/355/gaiadr3` into `Vec<GaiaMatch>`
/// (supporting cone queries with `_r` AND exact-ID queries without `_r`, with or without `pmRA`/`pmDE`).
pub fn parse_vizier_gaia_tsv(text: &str) -> Vec<GaiaMatch> {
    let mut header_seen = false;
    let mut has_pm = false;
    let mut has_r = false;
    let mut sep_seen = false;
    let mut out = Vec::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("DocumentRef:") {
            continue;
        }
        if !header_seen {
            if trimmed.starts_with("Source\t") && trimmed.contains("\tRA_ICRS\t") {
                header_seen = true;
                has_pm = trimmed.contains("\tpmRA\t") && trimmed.contains("\tpmDE\t");
                has_r = trimmed.ends_with("\t_r") || trimmed.contains("\t_r\t");
            }
            continue;
        }
        if !sep_seen {
            if trimmed.starts_with("---") {
                sep_seen = true;
            }
            continue;
        }
        let cols: Vec<&str> = line.split('\t').map(str::trim).collect();
        let off = if has_pm { 2 } else { 0 };
        let min_cols = 11 + off + if has_r { 1 } else { 0 };
        if cols.len() >= min_cols && !cols[0].is_empty() {
            let (Ok(ra_deg), Ok(dec_deg)) = (cols[1].parse::<f64>(), cols[2].parse::<f64>()) else {
                continue;
            };
            let sep_arcsec = if has_r {
                let Ok(r) = cols[11 + off].parse::<f64>() else {
                    continue;
                };
                r
            } else {
                0.0
            };
            let opt_f = |s: &str, scale: f64| {
                s.parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .map(|v| (v * scale).round() / scale)
            };
            let (pmra_mas_yr, pmdec_mas_yr) = if has_pm {
                (opt_f(cols[3], 1000.0), opt_f(cols[4], 1000.0))
            } else {
                (None, None)
            };
            let var_flag = (!cols[10 + off].is_empty()).then(|| cols[10 + off].to_string());
            out.push(GaiaMatch {
                source_id: cols[0].to_string(),
                sep_arcsec: (sep_arcsec * 1000.0).round() / 1000.0,
                ra_deg,
                dec_deg,
                pmra_mas_yr,
                pmdec_mas_yr,
                g_mag: opt_f(cols[3 + off], 1000.0),
                bp_rp: opt_f(cols[4 + off], 1000.0),
                parallax_mas: opt_f(cols[5 + off], 1000.0),
                parallax_err_mas: opt_f(cols[6 + off], 1000.0),
                teff_k: opt_f(cols[7 + off], 10.0),
                logg: opt_f(cols[8 + off], 1000.0),
                distance_pc: opt_f(cols[9 + off], 10.0),
                phot_variable_flag: var_flag,
            });
        }
    }
    out
}

fn query_vsx_cone(ra: f64, dec: f64, radius_arcsec: f64) -> io::Result<Option<VsxMatch>> {
    let args = vec![
        "-fsSL".to_string(),
        "--connect-timeout".to_string(),
        "5".to_string(),
        "--max-time".to_string(),
        "10".to_string(),
        "-G".to_string(),
        "--data-urlencode".to_string(),
        "-source=B/vsx/vsx".to_string(),
        "--data-urlencode".to_string(),
        format!("-c={ra:.6} {dec:+.6}"),
        "--data-urlencode".to_string(),
        format!("-c.rs={radius_arcsec:.2}"),
        "--data-urlencode".to_string(),
        "-out=Name,Type,Period,max,min,_r".to_string(),
        "--data-urlencode".to_string(),
        "-out.max=5".to_string(),
    ];
    let text = query_vizier_with_retry(&args)?;
    Ok(parse_vizier_vsx_tsv(&text))
}

/// Parses a CDS VizieR `asu-tsv` response for `B/vsx/vsx`, cleanly ignoring comment lines,
/// header/units lines, and empty-table `DocumentRef:` footers, and returns the closest match.
pub fn parse_vizier_vsx_tsv(text: &str) -> Option<VsxMatch> {
    let mut header_seen = false;
    let mut sep_seen = false;
    let mut best: Option<VsxMatch> = None;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("DocumentRef:") {
            continue;
        }
        if !header_seen {
            if trimmed.starts_with("Name\t") || trimmed.contains("\tType\t") {
                header_seen = true;
            }
            continue;
        }
        if !sep_seen {
            if trimmed.starts_with("---") {
                sep_seen = true;
            }
            continue;
        }
        // Data row: Name \t Type \t Period \t max \t min \t _r
        let cols: Vec<&str> = line.split('\t').map(str::trim).collect();
        if cols.len() >= 6 && !cols[0].is_empty() {
            let Ok(sep_arcsec) = cols[5].parse::<f64>() else {
                continue;
            };
            let sep_rounded = (sep_arcsec * 1000.0).round() / 1000.0;
            if best.as_ref().is_none_or(|b| sep_rounded < b.sep_arcsec) {
                let period_days = cols[2].parse::<f64>().ok();
                let max_mag = (!cols[3].is_empty()).then(|| cols[3].to_string());
                let min_mag = (!cols[4].is_empty()).then(|| cols[4].to_string());
                best = Some(VsxMatch {
                    name: cols[0].to_string(),
                    var_type: cols[1].to_string(),
                    period_days,
                    max_mag,
                    min_mag,
                    sep_arcsec: sep_rounded,
                });
            }
        }
    }
    best
}

fn query_2mass_cone(ra: f64, dec: f64, radius_arcsec: f64) -> io::Result<Option<TwoMassMatch>> {
    let args = vec![
        "-fsSL".to_string(),
        "--connect-timeout".to_string(),
        "5".to_string(),
        "--max-time".to_string(),
        "10".to_string(),
        "-G".to_string(),
        "--data-urlencode".to_string(),
        "-source=II/246/out".to_string(),
        "--data-urlencode".to_string(),
        format!("-c={ra:.6} {dec:+.6}"),
        "--data-urlencode".to_string(),
        format!("-c.rs={radius_arcsec:.2}"),
        "--data-urlencode".to_string(),
        "-out=2MASS,RAJ2000,DEJ2000,Jmag,Hmag,Kmag,_r".to_string(),
        "--data-urlencode".to_string(),
        "-out.max=5".to_string(),
    ];
    let text = query_vizier_with_retry(&args)?;
    Ok(parse_vizier_2mass_tsv(&text))
}

/// Parses a CDS VizieR `asu-tsv` response for `II/246/out` (2MASS PSC) and returns the closest match.
pub fn parse_vizier_2mass_tsv(text: &str) -> Option<TwoMassMatch> {
    let mut header_seen = false;
    let mut sep_seen = false;
    let mut best: Option<TwoMassMatch> = None;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("DocumentRef:") {
            continue;
        }
        if !header_seen {
            if trimmed.starts_with("2MASS\t") || trimmed.contains("\tRAJ2000\t") {
                header_seen = true;
            }
            continue;
        }
        if !sep_seen {
            if trimmed.starts_with("---") {
                sep_seen = true;
            }
            continue;
        }
        let cols: Vec<&str> = line.split('\t').map(str::trim).collect();
        if cols.len() >= 7 && !cols[0].is_empty() {
            let (Ok(ra_deg), Ok(dec_deg), Ok(sep_arcsec)) = (
                cols[1].parse::<f64>(),
                cols[2].parse::<f64>(),
                cols[6].parse::<f64>(),
            ) else {
                continue;
            };
            let sep_rounded = (sep_arcsec * 1000.0).round() / 1000.0;
            if best.as_ref().is_none_or(|b| sep_rounded < b.sep_arcsec) {
                let opt_f = |s: &str| {
                    s.parse::<f64>()
                        .ok()
                        .filter(|v| v.is_finite())
                        .map(|v| (v * 1000.0).round() / 1000.0)
                };
                let desig = if cols[0].starts_with("2MASS") {
                    cols[0].to_string()
                } else {
                    format!("2MASS J{}", cols[0])
                };
                best = Some(TwoMassMatch {
                    designation: desig,
                    sep_arcsec: sep_rounded,
                    ra_deg,
                    dec_deg,
                    j_mag: opt_f(cols[3]),
                    h_mag: opt_f(cols[4]),
                    k_mag: opt_f(cols[5]),
                });
            }
        }
    }
    best
}

/// Live single-coordinate enrichment against Gaia DR3 (with proper-motion propagation to Roman epoch ~2026.75),
/// 2MASS (if optical dropout), and AAVSO VSX.
pub fn query_catalogs_for_coord(
    ra: f64,
    dec: f64,
    radius_arcsec: f64,
) -> (Option<GaiaMatch>, Option<TwoMassMatch>, Option<VsxMatch>) {
    let (g, tm, v, _errs) = query_catalogs_for_coord_checked(ra, dec, radius_arcsec);
    (g, tm, v)
}

/// Live single-coordinate enrichment that also reports any catalog query failures explicitly
/// so guardrailed workflows never confuse a network/tool error with "no variable match found".
pub fn query_catalogs_for_coord_checked(
    ra: f64,
    dec: f64,
    radius_arcsec: f64,
) -> (
    Option<GaiaMatch>,
    Option<TwoMassMatch>,
    Option<VsxMatch>,
    Vec<String>,
) {
    let obs_epoch_yr = 2026.75;
    let mut errors = Vec::new();
    let gaia = match query_gaia_dr3_batch(&[(ra, dec)], radius_arcsec + 2.5) {
        Ok(rows) => closest_gaia_match_at_epoch(&rows, ra, dec, radius_arcsec, obs_epoch_yr),
        Err(e1) => match query_vizier_gaia_cone(ra, dec, radius_arcsec + 2.5) {
            Ok(rows) => closest_gaia_match_at_epoch(&rows, ra, dec, radius_arcsec, obs_epoch_yr),
            Err(e2) => {
                errors.push(format!("Gaia DR3 lookup failed (ESA: {e1}; VizieR: {e2})"));
                None
            }
        },
    };
    let two_mass = if gaia.as_ref().is_none_or(|g| g.sep_arcsec > 0.5) {
        query_2mass_cone(ra, dec, radius_arcsec.max(2.0))
            .ok()
            .flatten()
    } else {
        None
    };
    let vsx = match query_vsx_cone(ra, dec, radius_arcsec.max(2.5)) {
        Ok(v) => v,
        Err(e) => {
            errors.push(format!("AAVSO VSX lookup failed: {e}"));
            None
        }
    };
    (gaia, two_mass, vsx, errors)
}

/// Result of resolving an external official identifier (Gaia DR3 ID or VSX/OGLE name) to ICRS coordinates.
#[derive(Debug, Clone)]
pub struct ResolvedExternalObject {
    pub ra_deg: f64,
    pub dec_deg: f64,
    pub gaia_dr3: Option<GaiaMatch>,
    pub vsx: Option<VsxMatch>,
}

/// Resolves an external Gaia DR3 numeric source ID (`Gaia DR3 <id>` or `<15-19 digit id>`)
/// or an AAVSO VSX / OGLE name (`OGLE-BLG-ECL-168808`, etc.) into ICRS `(RA, Dec)` via ESA/VizieR.
pub fn resolve_external_id(query: &str) -> io::Result<Option<ResolvedExternalObject>> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(None);
    }

    // 1. Gaia DR3 source_id (either `Gaia DR3 <digits>` or bare 15-19 digit number).
    let maybe_gaia_digits = q
        .strip_prefix("Gaia DR3 ")
        .or_else(|| q.strip_prefix("gaia dr3 "))
        .or_else(|| q.strip_prefix("GAIA DR3 "))
        .or_else(|| q.strip_prefix("GaiaDR3 "))
        .map(str::trim)
        .or_else(|| {
            if q.len() >= 14 && q.bytes().all(|b| b.is_ascii_digit()) {
                Some(q)
            } else {
                None
            }
        });

    if let Some(digits) = maybe_gaia_digits {
        if digits.bytes().all(|b| b.is_ascii_digit()) && !digits.is_empty() {
            let adql = format!(
                "SELECT source_id, ra, dec, phot_g_mean_mag, bp_rp, parallax, parallax_error, teff_gspphot, logg_gspphot, distance_gspphot, phot_variable_flag, pmra, pmdec FROM gaiadr3.gaia_source WHERE source_id = {digits}"
            );
            let out = Command::new("curl")
                .args([
                    "-fsSL",
                    "--max-time",
                    "20",
                    "--data-urlencode",
                    "REQUEST=doQuery",
                    "--data-urlencode",
                    "LANG=ADQL",
                    "--data-urlencode",
                    "FORMAT=json",
                    "--data-urlencode",
                    &format!("QUERY={adql}"),
                    ESA_GAIA_TAP_URL,
                ])
                .output();
            if let Ok(o) = out {
                if o.status.success() {
                    if let Ok(mut rows) = parse_gaia_tap_json(&o.stdout) {
                        if let Some(g) = rows.pop() {
                            let (ra_ep, dec_ep) = propagate_gaia_position(&g, 2026.75);
                            return Ok(Some(ResolvedExternalObject {
                                ra_deg: ra_ep,
                                dec_deg: dec_ep,
                                gaia_dr3: Some(g),
                                vsx: None,
                            }));
                        }
                    }
                }
            }
            // Fallback to VizieR I/355/gaiadr3 by exact Source ID (with pmRA, pmDE).
            let args = vec![
                "-fsSL".to_string(),
                "--connect-timeout".to_string(),
                "5".to_string(),
                "--max-time".to_string(),
                "10".to_string(),
                "-G".to_string(),
                "--data-urlencode".to_string(),
                "-source=I/355/gaiadr3".to_string(),
                "--data-urlencode".to_string(),
                format!("Source={digits}"),
                "--data-urlencode".to_string(),
                "-out=Source,RA_ICRS,DE_ICRS,pmRA,pmDE,Gmag,BP-RP,Plx,e_Plx,Teff,logg,Dist,VarFlag,_r"
                    .to_string(),
                "--data-urlencode".to_string(),
                "-out.max=1".to_string(),
            ];
            if let Ok(text) = query_vizier_with_retry(&args) {
                if let Some(g) = parse_vizier_gaia_tsv(&text).into_iter().next() {
                    let (ra_ep, dec_ep) = propagate_gaia_position(&g, 2026.75);
                    return Ok(Some(ResolvedExternalObject {
                        ra_deg: ra_ep,
                        dec_deg: dec_ep,
                        gaia_dr3: Some(g),
                        vsx: None,
                    }));
                }
            }
            return Ok(None);
        }
    }

    // 2. AAVSO VSX / OGLE / GCVS variable star name lookup via VizieR B/vsx/vsx.
    let args = vec![
        "-fsSL".to_string(),
        "--connect-timeout".to_string(),
        "5".to_string(),
        "--max-time".to_string(),
        "10".to_string(),
        "-G".to_string(),
        "--data-urlencode".to_string(),
        "-source=B/vsx/vsx".to_string(),
        "--data-urlencode".to_string(),
        format!("Name={q}"),
        "--data-urlencode".to_string(),
        "-out=Name,RAJ2000,DEJ2000,Type,Period,max,min".to_string(),
        "--data-urlencode".to_string(),
        "-out.max=1".to_string(),
    ];
    if let Ok(text) = query_vizier_with_retry(&args) {
        let mut header_seen = false;
        let mut sep_seen = false;
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("DocumentRef:")
            {
                continue;
            }
            if !header_seen {
                if trimmed.starts_with("Name\t") {
                    header_seen = true;
                }
                continue;
            }
            if !sep_seen {
                if trimmed.starts_with("---") {
                    sep_seen = true;
                }
                continue;
            }
            let cols: Vec<&str> = line.split('\t').map(str::trim).collect();
            if cols.len() >= 7 && !cols[0].is_empty() {
                if let (Ok(ra_deg), Ok(dec_deg)) = (cols[1].parse::<f64>(), cols[2].parse::<f64>())
                {
                    return Ok(Some(ResolvedExternalObject {
                        ra_deg,
                        dec_deg,
                        gaia_dr3: None,
                        vsx: Some(VsxMatch {
                            name: cols[0].to_string(),
                            var_type: cols[3].to_string(),
                            period_days: cols[4].parse::<f64>().ok(),
                            max_mag: (!cols[5].is_empty()).then(|| cols[5].to_string()),
                            min_mag: (!cols[6].is_empty()).then(|| cols[6].to_string()),
                            sep_arcsec: 0.0,
                        }),
                    }));
                }
            }
        }
    }

    Ok(None)
}

/// Closest match from a local Transient Name Server (TNS) public CSV cache (`out/tns_public.csv`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TnsMatch {
    pub name: String,
    pub obj_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discovery_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redshift: Option<f64>,
    pub ra_deg: f64,
    pub dec_deg: f64,
    pub sep_arcsec: f64,
}

/// Closest known Solar System body returned by NASA JPL Small-Body Identification (`sb_ident.api`)
/// from Roman's L2 vantage point using verified spacecraft ephemeris (`xobs=x,y,z[,vx,vy,vz]`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JplMoverMatch {
    pub name: String,
    pub designation: String,
    pub sep_arcsec: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub v_mag: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate_arcsec_hr: Option<f64>,
}

fn parse_sexagesimal_deg(s: &str, is_ra: bool) -> Option<f64> {
    let mut t = s.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        t = t[1..t.len() - 1].trim();
    }
    if t.is_empty() {
        return None;
    }
    if !t.contains(':') && !t.contains(char::is_whitespace) && !t.contains('\'') && !t.contains('"')
    {
        let v = t.parse::<f64>().ok()?;
        if !v.is_finite() {
            return None;
        }
        if is_ra {
            return (0.0..360.0).contains(&v).then_some(v);
        }
        return (-90.0..=90.0).contains(&v).then_some(v);
    }
    let has_neg = t.starts_with('-');
    if is_ra && has_neg {
        return None;
    }
    let sign = if has_neg { -1.0 } else { 1.0 };
    let clean = t
        .strip_prefix('+')
        .or_else(|| t.strip_prefix('-'))
        .unwrap_or(t)
        .trim();
    let raw_parts: Vec<&str> = if clean.contains('\'') {
        // NASA JPL `sb_ident.api` declination format: `+02 44'52"` or `-28 51'12"` (and `dd mm'ss.s"`).
        if is_ra || clean.contains(':') || clean.matches('\'').count() != 1 {
            return None;
        }
        let no_quote = clean.strip_suffix('"').unwrap_or(clean);
        if no_quote.contains('"') {
            return None;
        }
        let (deg_min, sec_part) = no_quote.split_once('\'')?;
        let mut parts: Vec<&str> = deg_min.split_whitespace().collect();
        if parts.len() != 2 {
            return None;
        }
        let sec_trimmed = sec_part.trim();
        if !sec_trimmed.is_empty() {
            parts.push(sec_trimmed);
        }
        parts
    } else if clean.contains(':') {
        if clean.contains('"') {
            return None;
        }
        clean.split(':').collect()
    } else {
        if clean.contains('"') {
            return None;
        }
        clean.split_whitespace().collect()
    };
    if !(2..=3).contains(&raw_parts.len()) {
        return None;
    }
    // Strictly parse EVERY component (never drop invalid parts!) and disallow embedded signs.
    let mut vals = Vec::with_capacity(raw_parts.len());
    for part in &raw_parts {
        if part.is_empty() || part.starts_with('+') || part.starts_with('-') {
            return None;
        }
        let v = part.parse::<f64>().ok()?;
        if !v.is_finite() || v < 0.0 {
            return None;
        }
        vals.push(v);
    }
    let h_or_d = vals[0];
    let m = vals[1];
    let sec = vals.get(2).copied().unwrap_or(0.0);
    if h_or_d.fract() != 0.0 {
        return None;
    }
    if raw_parts.len() == 3 && m.fract() != 0.0 {
        return None;
    }
    if m >= 60.0 || sec >= 60.0 {
        return None;
    }
    let val = h_or_d + m / 60.0 + sec / 3600.0;
    if is_ra {
        (h_or_d < 24.0 && val < 24.0).then_some(val * 15.0)
    } else {
        let dec = sign * val;
        (h_or_d <= 90.0 && (-90.0..=90.0).contains(&dec)).then_some(dec)
    }
}

/// Searches a local Transient Name Server (TNS) public CSV cache (`out/tns_public.csv`) for any
/// cataloged supernova, nova, TDE, or kilonova within `radius_arcsec` of `(ra_deg, dec_deg)`.
///
/// Fails closed (`Err(InvalidData)`) if the file exists but is empty, lacks explicit `name`, `ra`,
/// and `dec` header columns, or contains zero parseable transient records — so an empty or corrupt
/// TNS cache can NEVER certify an unchecked transient as `NOVEL_CANDIDATE`!
pub fn query_tns_cache(
    ra_deg: f64,
    dec_deg: f64,
    radius_arcsec: f64,
    csv_path: &Path,
) -> io::Result<Option<TnsMatch>> {
    if !csv_path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(csv_path)?;
    let mut lines = text.lines();
    let Some(header_line) = lines.next() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "TNS CSV cache is empty",
        ));
    };
    let headers: Vec<String> = header_line
        .split(',')
        .map(|h| h.trim().trim_matches('"').to_ascii_lowercase())
        .collect();
    let find_col = |names: &[&str]| -> Option<usize> {
        headers.iter().position(|h| names.contains(&h.as_str()))
    };
    let Some(name_idx) = find_col(&["name", "objname", "tns_name"]) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "TNS CSV cache missing required name column",
        ));
    };
    let Some(ra_idx) = find_col(&["ra", "ra_deg", "radeg"]) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "TNS CSV cache missing required RA column",
        ));
    };
    let Some(dec_idx) = find_col(&["declination", "dec", "dec_deg", "decdeg"]) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "TNS CSV cache missing required Dec column",
        ));
    };
    let type_idx = find_col(&["type", "objtype", "object_type"]);
    let date_idx = find_col(&["discoverydate", "discovery_date", "disc_date"]);
    let z_idx = find_col(&["redshift", "z"]);

    let mut valid_rows = 0usize;
    let mut malformed_rows = 0usize;
    let mut best: Option<TnsMatch> = None;
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = trimmed
            .split(',')
            .map(|c| c.trim().trim_matches('"'))
            .collect();
        let (Some(&ra_s), Some(&dec_s), Some(&name_s)) =
            (cols.get(ra_idx), cols.get(dec_idx), cols.get(name_idx))
        else {
            malformed_rows += 1;
            continue;
        };
        if name_s.is_empty() {
            malformed_rows += 1;
            continue;
        }
        let (Some(ra), Some(dec)) = (
            parse_sexagesimal_deg(ra_s, true),
            parse_sexagesimal_deg(dec_s, false),
        ) else {
            malformed_rows += 1;
            continue;
        };
        if !ra.is_finite()
            || !dec.is_finite()
            || !(0.0..360.0).contains(&ra)
            || !(-90.0..=90.0).contains(&dec)
        {
            malformed_rows += 1;
            continue;
        }
        valid_rows += 1;
        let sep = angular_sep_arcsec(ra_deg, dec_deg, ra, dec);
        if sep <= radius_arcsec && best.as_ref().is_none_or(|b| sep < b.sep_arcsec) {
            best = Some(TnsMatch {
                name: name_s.to_string(),
                obj_type: type_idx
                    .and_then(|i| cols.get(i))
                    .map(|s| s.to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "Transient".to_string()),
                discovery_date: date_idx
                    .and_then(|i| cols.get(i))
                    .map(|s| s.to_string())
                    .filter(|s| !s.is_empty()),
                redshift: z_idx.and_then(|i| cols.get(i)).and_then(|s| s.parse().ok()),
                ra_deg: ra,
                dec_deg: dec,
                sep_arcsec: (sep * 1000.0).round() / 1000.0,
            });
        }
    }
    if valid_rows == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "TNS CSV cache contains zero valid transient rows",
        ));
    }
    if malformed_rows > 0 && best.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "TNS CSV cache contains {malformed_rows} malformed row(s); refusing to certify negative match"
            ),
        ));
    }
    Ok(best)
}

/// Formats RA in degrees into NASA JPL `sb_ident.api` hyphen-delimited sexagesimal hours
/// (`HH-MM-SS.SS`), carrying 60.00 rollover cleanly.
fn format_jpl_ra_sexagesimal(ra_deg: f64) -> String {
    let ra_h = ra_deg.rem_euclid(360.0) / 15.0;
    let total_cs = (ra_h * 3600.0 * 100.0).round() as u64 % (24 * 3600 * 100);
    let h = total_cs / (3600 * 100);
    let rem = total_cs % (3600 * 100);
    let m = rem / (60 * 100);
    let cs = rem % (60 * 100);
    format!("{h:02}-{m:02}-{:02}.{:02}", cs / 100, cs % 100)
}

/// Formats Dec in degrees into NASA JPL `sb_ident.api` hyphen-delimited sexagesimal degrees,
/// using `M` prefix for southern (negative) declinations per JPL SSD `sb_ident.api` specification.
fn format_jpl_dec_sexagesimal(dec_deg: f64) -> String {
    let clamped = dec_deg.clamp(-90.0, 90.0);
    let neg = clamped < 0.0;
    let total_ds = (clamped.abs() * 3600.0 * 10.0).round() as u64;
    let max_ds = 90 * 3600 * 10;
    let total_ds = total_ds.min(max_ds);
    let d = total_ds / (3600 * 10);
    let rem = total_ds % (3600 * 10);
    let m = rem / (60 * 10);
    let ds = rem % (60 * 10);
    let prefix = if neg && total_ds > 0 { "M" } else { "" };
    format!("{prefix}{d:02}-{m:02}-{:02}.{}", ds / 10, ds % 10)
}

/// Validates that an epoch's ephemeris frame and Cartesian position vector represent a
/// geocentric ICRF observer state suitable for NASA JPL `sb_ident.api` `xobs` (km from Earth
/// center). Rejects barycentric/heliocentric frames (e.g. `ICRS/BCRS`, `HELIOCENTRIC`, `SSB`),
/// missing/unrecognized frames, and positions outside `[100, 5_000_000]` km (Roman at Sun–Earth L2
/// is ~1.5 million km from Earth, whereas heliocentric/barycentric coordinates are ~150 million km).
pub fn validate_jpl_geocentric_ephemeris(
    frame: Option<&str>,
    pos_km: [f64; 3],
) -> Result<(), String> {
    if !pos_km.iter().all(|v| v.is_finite()) {
        return Err(
            "Non-finite spacecraft position vector for JPL sb_ident xobs query".to_string(),
        );
    }
    let pos_norm = (pos_km[0].powi(2) + pos_km[1].powi(2) + pos_km[2].powi(2)).sqrt();
    if !(100.0..=5_000_000.0).contains(&pos_norm) {
        return Err(format!(
            "Spacecraft position norm ({pos_norm:.2} km) is outside geocentric Earth-to-L2 bounds [100, 5000000] km required by JPL sb_ident.api xobs"
        ));
    }
    let Some(raw_frame) = frame.map(str::trim).filter(|s| !s.is_empty()) else {
        return Err(
            "Epoch lacks explicit ephemeris reference frame metadata required to verify geocentric ICRF coordinates for JPL xobs"
                .to_string(),
        );
    };
    let upper = raw_frame.to_ascii_uppercase();
    for forbidden in [
        "BCRS", "BARY", "HELIO", "SSB", "SUN", "ITRS", "ECLIPTIC", "TOPO",
    ] {
        if upper.contains(forbidden) {
            return Err(format!(
                "Ephemeris frame '{raw_frame}' is non-geocentric (JPL sb_ident.api xobs requires geocentric ICRF/GCRS coordinates)"
            ));
        }
    }
    let ok_frame = matches!(
        upper.as_str(),
        "GCRS" | "GEOCENTRIC" | "GEOCENTRIC_ICRF" | "GEOCENTRIC_ICRS"
    );
    if !ok_frame {
        return Err(format!(
            "Ephemeris reference frame '{raw_frame}' does not certify a geocentric origin for JPL sb_ident.api xobs (expected GCRS, GEOCENTRIC, GEOCENTRIC_ICRF, or GEOCENTRIC_ICRS)"
        ));
    }
    Ok(())
}

/// Builds validated query parameters for NASA JPL Small-Body Identification (`sb_ident.api`)
/// using the center + half-width FOV convention (`fov-ra-center`, `fov-dec-center`,
/// `fov-ra-hwidth`, `fov-dec-hwidth`), whole-second UTC `obs-time` (`YYYY-MM-DD_HH:MM:SS`), and
/// Roman's verified geocentric ICRF spacecraft state vector (`xobs=x,y,z[,vx,vy,vz]`, km & km/s)
/// because MPC code `289` is not yet registered in JPL's `obscode` table.
pub fn build_jpl_sbident_query_params(
    ra_deg: f64,
    dec_deg: f64,
    obs_time_utc: &str,
    fov_arcmin: f64,
    observer_pos_km: [f64; 3],
    observer_vel_kms: Option<[f64; 3]>,
) -> io::Result<Vec<(String, String)>> {
    if !ra_deg.is_finite() || !dec_deg.is_finite() || !(-90.0..=90.0).contains(&dec_deg) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Invalid coordinates for JPL sb_ident query: ra={ra_deg}, dec={dec_deg}"),
        ));
    }
    if !observer_pos_km.iter().all(|v| v.is_finite()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Non-finite spacecraft position vector for JPL sb_ident xobs query",
        ));
    }
    let pos_norm =
        (observer_pos_km[0].powi(2) + observer_pos_km[1].powi(2) + observer_pos_km[2].powi(2))
            .sqrt();
    if !(100.0..=5_000_000.0).contains(&pos_norm) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Spacecraft position vector norm ({pos_norm:.2} km) is outside geocentric Earth-to-L2 bounds [100, 5000000] km for JPL sb_ident xobs"
            ),
        ));
    }
    let xobs = match observer_vel_kms {
        Some(v) => {
            if !v.iter().all(|c| c.is_finite()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Non-finite spacecraft velocity vector for JPL sb_ident xobs query",
                ));
            }
            format!(
                "{:.3},{:.3},{:.3},{:.6},{:.6},{:.6}",
                observer_pos_km[0], observer_pos_km[1], observer_pos_km[2], v[0], v[1], v[2]
            )
        }
        None => format!(
            "{:.3},{:.3},{:.3}",
            observer_pos_km[0], observer_pos_km[1], observer_pos_km[2]
        ),
    };
    let normalized_in = obs_time_utc.trim().replace(' ', "T");
    let Some(t_sec) = crate::cutout::parse_iso_seconds(&normalized_in) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Invalid UTC observation timestamp for JPL sb_ident query: '{obs_time_utc}'"),
        ));
    };
    // JPL `sb_ident.api` rejects fractional seconds; round to nearest whole UTC second (`YYYY-MM-DD_HH:MM:SS`).
    let iso_whole = crate::cutout::format_iso_utc_from_seconds(t_sec.round());
    let obs_jpl = iso_whole
        .split('.')
        .next()
        .unwrap_or(&iso_whole)
        .trim_end_matches('Z')
        .replace('T', "_");
    let dec_hwidth_deg = (fov_arcmin.clamp(0.5, 30.0) / 120.0).max(0.01);
    let cos_dec = dec_deg.to_radians().cos().abs().max(0.1);
    let ra_hwidth_deg = (dec_hwidth_deg / cos_dec).min(5.0);
    Ok(vec![
        ("xobs".to_string(), xobs),
        ("obs-time".to_string(), obs_jpl),
        (
            "fov-ra-center".to_string(),
            format_jpl_ra_sexagesimal(ra_deg),
        ),
        (
            "fov-dec-center".to_string(),
            format_jpl_dec_sexagesimal(dec_deg),
        ),
        ("fov-ra-hwidth".to_string(), format!("{ra_hwidth_deg:.5}")),
        ("fov-dec-hwidth".to_string(), format!("{dec_hwidth_deg:.5}")),
        ("mag-required".to_string(), "false".to_string()),
    ])
}

/// Parses a NASA JPL `sb_ident.api` JSON response, surfacing API error payloads (`message`/`code`)
/// and malformed/incomplete responses (e.g. non-zero declared match counts without `data`, or
/// headerless rows without `fields`) as explicit `Err` instead of collapsing them to `Ok(None)`.
pub fn parse_jpl_sbident_response(
    body: &[u8],
    ra_deg: f64,
    dec_deg: f64,
    fov_arcmin: f64,
) -> io::Result<Option<JplMoverMatch>> {
    let val: serde_json::Value =
        serde_json::from_slice(body).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if let Some(msg) = val.get("message").and_then(|v| v.as_str()) {
        let code = val
            .get("code")
            .and_then(|v| {
                v.as_str()
                    .map(str::to_string)
                    .or_else(|| v.as_i64().map(|n| n.to_string()))
            })
            .unwrap_or_else(|| "API_ERROR".to_string());
        return Err(io::Error::other(format!(
            "JPL sb_ident.api error ({code}): {msg}"
        )));
    }
    let (count_label, declared_count_val, rows_opt, fields_val) =
        if let Some(r) = val.get("data_second_pass") {
            (
                "n_second_pass",
                val.get("n_second_pass"),
                r.as_array(),
                val.get("fields_second"),
            )
        } else if let Some(r) = val.get("data_first_pass") {
            (
                "n_first_pass",
                val.get("n_first_pass"),
                r.as_array(),
                val.get("fields_first"),
            )
        } else if let Some(r) = val.get("data") {
            (
                "n_first_pass",
                val.get("n_first_pass").or_else(|| val.get("n_second_pass")),
                r.as_array(),
                val.get("fields")
                    .or_else(|| val.get("fields_first"))
                    .or_else(|| val.get("fields_second")),
            )
        } else {
            ("", None, None, None)
        };
    let Some(rows) = rows_opt else {
        // Explicit zero-match responses carry `n_first_pass == 0` or `n_second_pass == 0` with no data array.
        // Any declared count > 0 without data rows MUST fail closed as `InvalidData`.
        let n1 = val.get("n_first_pass");
        let n2 = val.get("n_second_pass");
        if n1.is_none() && n2.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "JPL sb_ident.api response missing data and count fields",
            ));
        }
        for (label, opt) in [("n_first_pass", n1), ("n_second_pass", n2)] {
            if let Some(cv) = opt {
                match cv.as_u64() {
                    Some(0) => {}
                    Some(n) => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!(
                                "JPL sb_ident.api response declares {label}={n} but omits data rows"
                            ),
                        ));
                    }
                    None => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("JPL sb_ident.api response has non-integer {label}"),
                        ));
                    }
                }
            }
        }
        return Ok(None);
    };
    if let Some(cv) = declared_count_val {
        let Some(declared_n) = cv.as_u64() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("JPL sb_ident.api response has non-integer {count_label}"),
            ));
        };
        if declared_n != rows.len() as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "JPL sb_ident.api response count mismatch: {count_label}={declared_n} but received {} row(s)",
                    rows.len()
                ),
            ));
        }
    }
    if rows.is_empty() {
        return Ok(None);
    }
    let fields: Vec<&str> = fields_val
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
        .unwrap_or_default();
    if fields.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "JPL sb_ident.api response contains data rows without field definitions",
        ));
    }
    let idx_name = fields
        .iter()
        .position(|&f| {
            let l = f.to_ascii_lowercase();
            l == "object name" || l.contains("object") || l == "name"
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "JPL sb_ident.api fields missing Object name column",
            )
        })?;
    let idx_ra = fields
        .iter()
        .position(|&f| {
            let l = f.to_ascii_lowercase();
            (l.contains("astrometric ra") || l == "ra" || l.starts_with("ra "))
                && !l.contains("dist")
                && !l.contains("rate")
                && !l.contains("err")
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "JPL sb_ident.api fields missing Astrometric RA column",
            )
        })?;
    let idx_dec = fields
        .iter()
        .position(|&f| {
            let l = f.to_ascii_lowercase();
            (l.contains("astrometric dec") || l == "dec" || l.starts_with("dec "))
                && !l.contains("dist")
                && !l.contains("rate")
                && !l.contains("err")
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "JPL sb_ident.api fields missing Astrometric Dec column",
            )
        })?;
    let idx_vmag = fields.iter().position(|&f| {
        let l = f.to_ascii_lowercase();
        l == "vmag" || (l.contains("magnitude") && !l.contains("err"))
    });
    let idx_dra = fields.iter().position(|&f| {
        let l = f.to_ascii_lowercase();
        (l.contains("ra rate") || l.contains("dra")) && !l.contains("err")
    });
    let idx_ddec = fields.iter().position(|&f| {
        let l = f.to_ascii_lowercase();
        (l.contains("dec rate") || l.contains("ddec")) && !l.contains("err")
    });

    let mut parsed_rows = 0usize;
    let mut malformed_rows = 0usize;
    let mut best: Option<JplMoverMatch> = None;
    for row in rows {
        let Some(arr) = row.as_array() else {
            malformed_rows += 1;
            continue;
        };
        let name = arr
            .get(idx_name)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let ra_s = arr.get(idx_ra).and_then(|v| v.as_str()).unwrap_or("");
        let dec_s = arr.get(idx_dec).and_then(|v| v.as_str()).unwrap_or("");
        if name.is_empty() {
            malformed_rows += 1;
            continue;
        }
        let (Some(ra), Some(dec)) = (
            parse_sexagesimal_deg(ra_s, true),
            parse_sexagesimal_deg(dec_s, false),
        ) else {
            malformed_rows += 1;
            continue;
        };
        parsed_rows += 1;
        let sep = angular_sep_arcsec(ra_deg, dec_deg, ra, dec);
        if sep <= fov_arcmin * 60.0 && best.as_ref().is_none_or(|b| sep < b.sep_arcsec) {
            let parse_num = |idx_opt: Option<usize>| -> Option<f64> {
                idx_opt.and_then(|i| arr.get(i)).and_then(|v| {
                    v.as_str()
                        .and_then(|s| s.trim().parse::<f64>().ok())
                        .or_else(|| v.as_f64())
                        .filter(|x| x.is_finite())
                })
            };
            let v_mag = parse_num(idx_vmag);
            let dra = parse_num(idx_dra);
            let ddec = parse_num(idx_ddec);
            let rate = match (dra, ddec) {
                (Some(a), Some(b)) => Some((a.hypot(b) * 100.0).round() / 100.0),
                _ => None,
            };
            best = Some(JplMoverMatch {
                designation: name.clone(),
                name,
                sep_arcsec: (sep * 100.0).round() / 100.0,
                v_mag,
                rate_arcsec_hr: rate,
            });
        }
    }
    if malformed_rows > 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "JPL sb_ident.api response contains {malformed_rows} malformed row(s) out of {} (refusing to certify partial/negative result)",
                rows.len()
            ),
        ));
    }
    if parsed_rows == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "JPL sb_ident.api response contained rows but zero parseable RA/Dec coordinates",
        ));
    }
    Ok(best)
}

/// Queries NASA JPL Small-Body Identification (`sb_ident.api`) from Roman's verified L2
/// geocentric ICRF state (`xobs=x,y,z[,vx,vy,vz]`) to test whether a detected moving track
/// matches a known asteroid, Trojan, or TNO.
pub fn query_jpl_sbident_l2(
    ra_deg: f64,
    dec_deg: f64,
    obs_time_utc: &str,
    fov_arcmin: f64,
    observer_pos_km: [f64; 3],
    observer_vel_kms: Option<[f64; 3]>,
) -> io::Result<Option<JplMoverMatch>> {
    let params = build_jpl_sbident_query_params(
        ra_deg,
        dec_deg,
        obs_time_utc,
        fov_arcmin,
        observer_pos_km,
        observer_vel_kms,
    )?;
    let mut cmd = Command::new("curl");
    cmd.args([
        "-sSL",
        "--connect-timeout",
        "15",
        "--max-time",
        "90",
        "-G",
        "-w",
        "\n%{http_code}",
    ]);
    for (k, v) in &params {
        cmd.arg("--data-urlencode").arg(format!("{k}={v}"));
    }
    cmd.arg("https://ssd-api.jpl.nasa.gov/sb_ident.api");
    let out = cmd.output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "JPL sb_ident.api curl exited with status {}",
            out.status
        )));
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    let (body_str, code_str) = raw.rsplit_once('\n').unwrap_or((raw.as_ref(), "0"));
    let http_code: u16 = code_str.trim().parse().unwrap_or(0);
    if http_code >= 400 {
        // Parse structured JPL error message when available so caller sees the exact reason.
        if let Err(api_err) =
            parse_jpl_sbident_response(body_str.as_bytes(), ra_deg, dec_deg, fov_arcmin)
        {
            return Err(io::Error::other(format!("HTTP {http_code}: {api_err}")));
        }
        return Err(io::Error::other(format!(
            "JPL sb_ident.api returned HTTP {http_code}"
        )));
    }
    parse_jpl_sbident_response(body_str.as_bytes(), ra_deg, dec_deg, fov_arcmin)
}

/// Maps catalog cross-match outcomes into the canonical orthogonal `NoveltyStatus`.
#[allow(clippy::too_many_arguments)]
pub fn map_entry_novelty_status(
    is_known_exoplanet: bool,
    is_known_mover: bool,
    is_known_tns: bool,
    is_known_variable: bool,
    catalog_error: bool,
    catalog_skipped: bool,
    is_vetted_pass: bool,
) -> crate::planet::NoveltyStatus {
    use crate::planet::NoveltyStatus;
    if is_known_exoplanet {
        NoveltyStatus::ConfirmedExoplanetRedetected
    } else if is_known_mover {
        NoveltyStatus::KnownMpcMover
    } else if is_known_tns {
        NoveltyStatus::KnownTnsTransient
    } else if is_known_variable {
        NoveltyStatus::KnownVariable
    } else if catalog_error {
        NoveltyStatus::UnverifiedCatalogError
    } else if catalog_skipped {
        NoveltyStatus::UnverifiedCatalogSkipped
    } else if is_vetted_pass {
        NoveltyStatus::NovelCandidate
    } else {
        NoveltyStatus::NeedsFollowup
    }
}
