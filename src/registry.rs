use crate::archive::RomanArchive;
use crate::timeseries::ProofPacket;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::Duration;

const ESA_GAIA_TAP_URL: &str = "https://gea.esac.esa.int/tap-server/tap/sync";
const VIZIER_TSV_URL: &str = "https://vizier.cfa.harvard.edu/viz-bin/asu-tsv";

/// Configuration for cross-matching Proof Packet candidates against Gaia DR3 and AAVSO VSX.
#[derive(Debug, Clone)]
pub struct CrossmatchConfig {
    pub radius_arcsec: f64,
    pub limit: usize,
    pub query_gaia: bool,
    pub query_vsx: bool,
}

impl Default for CrossmatchConfig {
    fn default() -> Self {
        Self {
            radius_arcsec: 2.0,
            limit: 25,
            query_gaia: true,
            query_vsx: true,
        }
    }
}

/// Closest Gaia DR3 catalog match within the search radius.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GaiaMatch {
    pub source_id: String,
    pub sep_arcsec: f64,
    pub ra_deg: f64,
    pub dec_deg: f64,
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

/// Shareable, citable registry record for one Roman variable / transit / microlensing candidate.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateRegistryEntry {
    pub star_id: usize,
    pub j2000_coord: String,
    pub ra_deg: f64,
    pub dec_deg: f64,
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
    pub vsx: Option<VsxMatch>,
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
    pub total_checked: usize,
    pub gaia_matched: usize,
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

    // 1. Batch-query ESA Gaia DR3 TAP in chunks of 15 coordinates per ADQL request.
    //    If ESA Gaia TAP is temporarily unavailable (e.g. HTTP 503 maintenance), automatically
    //    fall back to Harvard CfA VizieR (`I/355/gaiadr3`).
    let mut gaia_pool: Vec<GaiaMatch> = Vec::new();
    let mut gaia_provider = if cfg.query_gaia {
        "esa_gaia_tap".to_string()
    } else {
        "skipped".to_string()
    };
    let mut use_vizier_gaia_fallback = false;
    if cfg.query_gaia {
        for chunk in coords.chunks(15) {
            match query_gaia_dr3_batch(chunk, cfg.radius_arcsec) {
                Ok(mut rows) => gaia_pool.append(&mut rows),
                Err(e) => {
                    eprintln!(
                        "Note: ESA Gaia DR3 TAP unavailable ({e}); falling back to VizieR CfA Gaia DR3 (I/355/gaiadr3)..."
                    );
                    use_vizier_gaia_fallback = true;
                    gaia_provider = "vizier_cfa_gaiadr3".to_string();
                    break;
                }
            }
        }
    }

    // 2. Match each candidate to its closest Gaia DR3 source and query AAVSO VSX.
    let mut entries = Vec::with_capacity(targets.len());
    let mut gaia_matched = 0usize;
    let mut known_variables = 0usize;
    let mut novel_candidates = 0usize;
    let mut catalog_errors = 0usize;

    for (idx, p) in targets.iter().enumerate() {
        let ra = p.ra_deg.unwrap();
        let dec = p.dec_deg.unwrap();

        let (gaia_match, gaia_ok) = if !cfg.query_gaia {
            (None, true)
        } else if use_vizier_gaia_fallback {
            if idx > 0 {
                thread::sleep(Duration::from_millis(120));
            }
            match query_vizier_gaia_cone(ra, dec, cfg.radius_arcsec) {
                Ok(rows) => (closest_gaia_match(&rows, ra, dec, cfg.radius_arcsec), true),
                Err(e) => {
                    eprintln!(
                        "Warning: VizieR Gaia DR3 query failed for Star #{}: {e}",
                        p.star_id
                    );
                    (None, false)
                }
            }
        } else {
            (
                closest_gaia_match(&gaia_pool, ra, dec, cfg.radius_arcsec),
                true,
            )
        };
        if gaia_match.is_some() {
            gaia_matched += 1;
        }

        let (vsx_match, vsx_ok) = if cfg.query_vsx {
            if idx > 0 {
                thread::sleep(Duration::from_millis(250));
            }
            match query_vsx_cone(ra, dec, cfg.radius_arcsec.max(2.5)) {
                Ok(v) => (v, true),
                Err(e) => {
                    eprintln!("Warning: VSX query failed for Star #{}: {e}", p.star_id);
                    (None, false)
                }
            }
        } else {
            (None, true)
        };

        if !gaia_ok || !vsx_ok {
            catalog_errors += 1;
        }

        let host_classification = if !gaia_ok {
            "gaia_lookup_unavailable".to_string()
        } else {
            classify_host_star(gaia_match.as_ref())
        };
        let novelty_status = if !vsx_ok && vsx_match.is_none() {
            "UNVERIFIED_CATALOG_ERROR".to_string()
        } else {
            classify_novelty(&p.vetting_status, gaia_match.as_ref(), vsx_match.as_ref())
        };
        if novelty_status == "KNOWN_VARIABLE" {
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

        entries.push(CandidateRegistryEntry {
            star_id: p.star_id,
            j2000_coord: format_sexagesimal_j2000(ra, dec),
            ra_deg: ra,
            dec_deg: dec,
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
            vsx: vsx_match,
        });
    }

    let registry = CandidateRegistry {
        schema_version: 1,
        archive_dir: archive.root().display().to_string(),
        catalog_digest: manifest.catalog_digest,
        snapshot_digest: manifest.snapshot_digest,
        filter: manifest.filter,
        detector: manifest.detector,
        search_radius_arcsec: cfg.radius_arcsec,
        gaia_provider,
        total_checked: entries.len(),
        gaia_matched,
        known_variables,
        novel_candidates,
        catalog_errors,
        entries,
    };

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
        "star_id,j2000,ra_deg,dec_deg,classification,vetting,novelty,host_type,ab_mag,amp_mag,eta,shift_px,bls_depth_pct,bls_snr,gaia_dr3_id,gaia_sep_arcsec,gaia_g_mag,gaia_teff_k,gaia_logg,gaia_dist_pc,gaia_var,vsx_name,vsx_type,vsx_period_d"
    )?;
    for e in &reg.entries {
        let g = e.gaia_dr3.as_ref();
        let v = e.vsx.as_ref();
        let opt_f = |o: Option<f64>| o.map(|x| format!("{x:.4}")).unwrap_or_default();
        writeln!(
            w,
            "{},\"{}\",{:.7},{:.7},{},{},{},{},{:.2},{:.3},{:.2},{:.3},{},{},{},{},{},{},{},{},{},\"{}\",{},{}",
            e.star_id,
            e.j2000_coord,
            e.ra_deg,
            e.dec_deg,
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
            v.map(|x| x.name.as_str()).unwrap_or(""),
            v.map(|x| x.var_type.as_str()).unwrap_or(""),
            opt_f(v.and_then(|x| x.period_days)),
        )?;
    }
    w.flush()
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

/// Determines whether a candidate matches a previously cataloged variable star or is potentially novel.
pub fn classify_novelty(
    vetting_status: &str,
    gaia: Option<&GaiaMatch>,
    vsx: Option<&VsxMatch>,
) -> String {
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

fn closest_gaia_match(pool: &[GaiaMatch], ra: f64, dec: f64, max_arcsec: f64) -> Option<GaiaMatch> {
    let mut best: Option<GaiaMatch> = None;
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
        "SELECT source_id, ra, dec, phot_g_mean_mag, bp_rp, parallax, parallax_error, teff_gspphot, logg_gspphot, distance_gspphot, phot_variable_flag FROM gaiadr3.gaia_source WHERE {}",
        conds.join(" OR ")
    );

    let mut last_err = io::Error::other("ESA Gaia DR3 TAP request failed");
    for attempt in 0..3 {
        if attempt > 0 {
            thread::sleep(Duration::from_millis(1000 * attempt as u64));
        }
        let out = Command::new("curl")
            .args([
                "-fsSL",
                "--max-time",
                "25",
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

/// Returns true when VizieR returns an HTTP 200 payload containing a backend DB outage banner
/// or a truncated response missing the catalog `#Table` / `#Column` schema header.
pub fn is_vizier_backend_error(text: &str) -> bool {
    text.contains("STDB_ERR")
        || text.contains("-- no connection")
        || text.contains("No server is available")
        || text.contains("#RESOURCE=\n")
        || text.contains("#RESOURCE=\r\n")
        || !(text.contains("#Table") || text.contains("#Column") || text.contains("DocumentRef:"))
}

fn query_vizier_with_retry(args: &[String]) -> io::Result<String> {
    let mut last_err = io::Error::other("VizieR request failed");
    for attempt in 0..4 {
        if attempt > 0 {
            thread::sleep(Duration::from_millis(700 * (1u64 << (attempt - 1))));
        }
        let out = Command::new("curl").args(args).output()?;
        if !out.status.success() {
            last_err = io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string());
            continue;
        }
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        if !is_vizier_backend_error(&text) {
            return Ok(text);
        }
        last_err = io::Error::new(
            io::ErrorKind::InvalidData,
            "VizieR backend transiently unavailable (STDB_ERR / rate limit)",
        );
    }
    Err(last_err)
}

fn query_vizier_gaia_cone(ra: f64, dec: f64, radius_arcsec: f64) -> io::Result<Vec<GaiaMatch>> {
    let args = vec![
        "-fsSL".to_string(),
        "--max-time".to_string(),
        "20".to_string(),
        "-G".to_string(),
        "--data-urlencode".to_string(),
        "-source=I/355/gaiadr3".to_string(),
        "--data-urlencode".to_string(),
        format!("-c={ra:.6} {dec:+.6}"),
        "--data-urlencode".to_string(),
        format!("-c.rs={radius_arcsec:.2}"),
        "--data-urlencode".to_string(),
        "-out=Source,RA_ICRS,DE_ICRS,Gmag,BP-RP,Plx,e_Plx,Teff,logg,Dist,VarFlag,_r".to_string(),
        "--data-urlencode".to_string(),
        "-out.max=5".to_string(),
        VIZIER_TSV_URL.to_string(),
    ];
    let text = query_vizier_with_retry(&args)?;
    Ok(parse_vizier_gaia_tsv(&text))
}

/// Parses a CDS VizieR `asu-tsv` response for `I/355/gaiadr3` into `Vec<GaiaMatch>`.
pub fn parse_vizier_gaia_tsv(text: &str) -> Vec<GaiaMatch> {
    let mut header_seen = false;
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
        if cols.len() >= 12 && !cols[0].is_empty() {
            let (Ok(ra_deg), Ok(dec_deg), Ok(sep_arcsec)) = (
                cols[1].parse::<f64>(),
                cols[2].parse::<f64>(),
                cols[11].parse::<f64>(),
            ) else {
                continue;
            };
            let opt_f = |s: &str, scale: f64| {
                s.parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .map(|v| (v * scale).round() / scale)
            };
            let var_flag = (!cols[10].is_empty()).then(|| cols[10].to_string());
            out.push(GaiaMatch {
                source_id: cols[0].to_string(),
                sep_arcsec: (sep_arcsec * 1000.0).round() / 1000.0,
                ra_deg,
                dec_deg,
                g_mag: opt_f(cols[3], 1000.0),
                bp_rp: opt_f(cols[4], 1000.0),
                parallax_mas: opt_f(cols[5], 1000.0),
                parallax_err_mas: opt_f(cols[6], 1000.0),
                teff_k: opt_f(cols[7], 10.0),
                logg: opt_f(cols[8], 1000.0),
                distance_pc: opt_f(cols[9], 10.0),
                phot_variable_flag: var_flag,
            });
        }
    }
    out
}

fn query_vsx_cone(ra: f64, dec: f64, radius_arcsec: f64) -> io::Result<Option<VsxMatch>> {
    let args = vec![
        "-fsSL".to_string(),
        "--max-time".to_string(),
        "15".to_string(),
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
        VIZIER_TSV_URL.to_string(),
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
