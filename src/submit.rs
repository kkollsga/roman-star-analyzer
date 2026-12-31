//! Guardrailed scientific submission exporter for NASA ExoFOP / RNAAS / AAVSO VSX.
//!
//! Enforces strict observatory-grade scientific, astrometric, provenance, and archive-integrity
//! guardrails so early single-window dips, unvetted artifacts, blended binaries, and known
//! stellar variables can NEVER be accidentally exported as observatory submission packets.

use crate::archive::{ApertureChoice, ExtractionProfile, RomanArchive};
use crate::lookup::{lookup_object, render_dossier_html, LookupConfig, ObjectDossier};
use crate::registry::{query_catalogs_for_coord_checked, CandidateRegistry};
use crate::share::{is_official_stsci_uri, VerificationReceipt};
use crate::timeseries::{reanalyze_archive, ReanalyzeConfig};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Minimum time baseline (hours) required for periodic exoplanet transit submissions (3 full days).
pub const MIN_TRANSIT_BASELINE_HOURS: f64 = 72.0;
/// Minimum distinct observed transit events required for periodic transit submissions.
pub const MIN_DISTINCT_TRANSIT_EVENTS: usize = 3;
/// Minimum valid DQ-clean in-transit points required for periodic transit submissions.
pub const MIN_VALID_IN_TRANSIT_POINTS: usize = 6;
/// Minimum BLS SNR required for observatory-grade transit submissions.
pub const MIN_TRANSIT_BLS_SNR: f64 = 8.0;
/// Maximum fractional transit depth allowed without companion spectroscopy (5% = 50,000 ppm).
pub const MAX_TRANSIT_DEPTH_FRAC: f64 = 0.05;
/// Minimum time baseline (hours) required for planetary microlensing submissions (2 full days).
pub const MIN_MICROLENSING_BASELINE_HOURS: f64 = 48.0;
/// Minimum localized planetary caustic anomaly significance (sigma) for microlensing submissions.
pub const MIN_MICROLENSING_ANOMALY_SNR: f64 = 5.0;
/// Maximum allowed event centroid shift (pixels) for any submission (~27.5 mas at 0.11"/px).
pub const MAX_CENTROID_SHIFT_PX: f32 = 0.25;
/// Minimum DQ-clean epochs required for exoplanet submissions.
pub const MIN_EXOPLANET_CLEAN_EPOCHS: usize = 12;
/// Minimum DQ-clean epochs required for novel variable star (AAVSO VSX) submissions.
pub const MIN_VARIABLE_CLEAN_EPOCHS: usize = 10;
/// Minimum time baseline (hours) required for novel variable star (AAVSO VSX) submissions.
pub const MIN_VARIABLE_BASELINE_HOURS: f64 = 12.0;

const ALLOWED_SUBMISSION_FILES: &[&str] = &[
    "submission_packet.json",
    "light_curve.csv",
    "REPORT.md",
    "dossier.html",
];

/// Target reporting track for `export-submission`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmissionTrack {
    /// NASA ExoFOP / CTOI / RNAAS exoplanet candidate submission (strictest guardrails).
    Exoplanet,
    /// AAVSO VSX / TNS novel uncataloged variable star or eclipsing binary submission.
    Variable,
}

impl SubmissionTrack {
    pub fn from_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "exoplanet" | "exofop" | "planet" | "ctoi" => Some(Self::Exoplanet),
            "variable" | "vsx" | "aavso" => Some(Self::Variable),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Exoplanet => "exoplanet",
            Self::Variable => "variable",
        }
    }
}

/// Configuration for evaluating and exporting a guardrailed scientific submission bundle.
#[derive(Debug, Clone)]
pub struct SubmissionConfig {
    pub track: SubmissionTrack,
    pub lookup: LookupConfig,
    /// Require a valid snapshot-bound `verification.json` receipt minted by live STScI S3 replay
    /// (default: `true`; set `false` only for local offline dry-runs before CI verification).
    pub require_verified_receipt: bool,
    /// Allow overwriting an existing submission directory containing only submission artifacts.
    pub force: bool,
}

impl Default for SubmissionConfig {
    fn default() -> Self {
        Self {
            track: SubmissionTrack::Exoplanet,
            lookup: LookupConfig {
                allow_online_resolve: false,
                enrich_online: false,
                fetch_rgb_cutouts: false,
                ..Default::default()
            },
            require_verified_receipt: true,
            force: false,
        }
    }
}

/// Result of one individual scientific or provenance guardrail check.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardrailCheck {
    pub name: String,
    pub passed: bool,
    pub measured: String,
    pub threshold: String,
    pub detail: String,
}

/// Sanitized ephemeris summary for ExoFOP / AAVSO VSX submission packets.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmissionEphemeris {
    pub signal_channel: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period_hr: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period_days: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub t_mid_hr: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_hr: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depth_ppm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bls_snr: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distinct_transit_events: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub odd_even_ratio: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lens_a_max: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lens_t_e_hr: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lens_delta_chi2: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anomaly_snr: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anomaly_duration_hr: Option<f64>,
}

/// Sanitized, privacy-stripped machine-readable submission packet (`submission_packet.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmissionPacket {
    pub schema_version: u32,
    pub track: String,
    pub unverified_draft: bool,
    pub recommended_portal: String,
    pub candidate_id: String,
    pub j2000_coord: String,
    pub ra_deg: f64,
    pub dec_deg: f64,
    pub star_id: usize,
    pub sector_label: String,
    pub filter: Option<String>,
    pub detector: Option<String>,
    pub aperture_used: String,
    pub median_ab_mag: f32,
    pub amplitude_mag: f32,
    pub var_chi2_red: f32,
    pub event_centroid_shift_px: f32,
    pub centroid_rms_px: f32,
    pub classification: String,
    pub vetting_status: String,
    pub novelty_status: String,
    pub host_classification: String,
    pub clean_epochs: usize,
    pub total_epochs: usize,
    pub time_span_hours: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gaia_dr3_source_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub two_mass_designation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeris: Option<SubmissionEphemeris>,
    pub profile_version: String,
    pub profile_digest: String,
    pub catalog_digest: String,
    pub snapshot_digest: String,
    pub source_uris: Vec<String>,
    pub guardrails: Vec<GuardrailCheck>,
}

/// Evaluation and export report returned by `export-submission`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmissionExportReport {
    pub eligible: bool,
    pub exported: bool,
    pub track: String,
    pub candidate_id: String,
    pub star_id: usize,
    pub classification: String,
    pub vetting_status: String,
    pub passed_checks: usize,
    pub total_checks: usize,
    pub blocking_reasons: Vec<String>,
    pub guardrails: Vec<GuardrailCheck>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files_written: Vec<String>,
}

/// Counts distinct integer transit cycle indices that contain at least one DQ-clean in-transit
/// observation within `±0.6 * duration_hr` of the folded transit center.
pub fn count_distinct_transit_events(
    dossier: &ObjectDossier,
    t_mid_hr: f64,
    period_hr: f64,
    duration_hr: f64,
) -> usize {
    if !period_hr.is_finite() || period_hr <= 0.0 || !duration_hr.is_finite() || duration_hr <= 0.0
    {
        return 0;
    }
    let half_win = (duration_hr * 0.60).max(0.08);
    let mut cycles = BTreeSet::<i64>::new();
    for pt in &dossier.light_curve {
        if !pt.dq_clean_primary {
            continue;
        }
        let k = ((pt.hours - t_mid_hr) / period_hr).round() as i64;
        let center = t_mid_hr + (k as f64) * period_hr;
        if (pt.hours - center).abs() <= half_win {
            cycles.insert(k);
        }
    }
    cycles.len()
}

pub struct GuardrailEvaluation {
    pub checks: Vec<GuardrailCheck>,
    pub ephemeris: Option<SubmissionEphemeris>,
    pub accepted_uris: Vec<String>,
    pub effective_vetting: String,
    pub receipt_ok: bool,
}

/// Evaluates all scientific, astrometric, archive-wide veto (`BLENDED_BINARY`, `EPOCH_SYSTEMATIC`),
/// catalog-novelty, and provenance guardrails on a looked-up `ObjectDossier` without writing files.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_submission_guardrails(
    dossier: &ObjectDossier,
    archive_dir: &Path,
    track: SubmissionTrack,
    require_verified_receipt: bool,
    aperture: ApertureChoice,
    catalog_checked_clean: bool,
    catalog_check_errors: &[String],
) -> io::Result<GuardrailEvaluation> {
    let mut checks = Vec::new();
    let archive = RomanArchive::open_existing(archive_dir)?;
    let val = archive.validate()?;
    let manifest = archive.load_manifest()?;
    let expected_profile = ExtractionProfile::for_options(
        manifest.extraction_profile.max_stars_cap,
        manifest.extraction_profile.use_dumo,
    );
    let canonical_digest = expected_profile.digest();
    let archive_profile_ok = manifest.profile_digest == canonical_digest
        && ExtractionProfile::is_accepted_canonical_digest(&manifest.profile_digest);

    // Run read-only archive-wide reanalysis in memory with `force_include_star_id` so
    // `BLENDED_BINARY` and `EPOCH_SYSTEMATIC` vetoes can NEVER be bypassed in crowded fields
    // or when `analysis/proof_packets.json` is absent. Fail closed if vetting is unavailable!
    let mut effective_vetting = "ARCHIVE_VETTING_UNAVAILABLE".to_string();
    let mut effective_confidence = "UNKNOWN".to_string();
    if val.valid
        && manifest
            .epochs
            .iter()
            .filter(|e| e.alignment_accepted)
            .count()
            >= 2
    {
        let re_cfg = ReanalyzeConfig {
            aperture,
            top_candidates: 200,
            write_outputs: false,
            force_include_star_id: Some(dossier.star_id),
            ..Default::default()
        };
        if let Ok((_sum, packets)) = reanalyze_archive(&archive, &re_cfg) {
            if let Some(pkt) = packets.iter().find(|p| p.star_id == dossier.star_id) {
                effective_vetting = pkt.vetting_status.clone();
                effective_confidence = pkt.confidence.clone().unwrap_or_else(|| "LOW".to_string());
            }
        }
    }

    // 1. Archive cryptographic integrity & canonical profile
    let archive_ok = val.valid && archive_profile_ok;
    checks.push(GuardrailCheck {
        name: "archive_integrity_and_profile".into(),
        passed: archive_ok,
        measured: format!(
            "valid={}, profile={}",
            val.valid, manifest.extraction_profile.algorithm_version
        ),
        threshold: format!("valid=true, digest={}", &canonical_digest[..12]),
        detail: if archive_ok {
            "Archive passes SHA-256 validation and matches canonical RCE3 profile".into()
        } else {
            format!(
                "Archive validation failed or uses non-canonical profile ({:?})",
                val.errors
            )
        },
    });

    // 2. Official NASA/STScI S3 provenance on every accepted epoch
    let accepted_uris: Vec<String> = manifest
        .epochs
        .iter()
        .filter(|e| e.alignment_accepted)
        .map(|e| e.source_uri.clone())
        .collect();
    let stsci_ok =
        !accepted_uris.is_empty() && accepted_uris.iter().all(|u| is_official_stsci_uri(u));
    checks.push(GuardrailCheck {
        name: "official_stsci_provenance".into(),
        passed: stsci_ok,
        measured: format!("{} accepted epochs", accepted_uris.len()),
        threshold: "100% official STScI S3 URIs".into(),
        detail: if stsci_ok {
            "All epochs reference immutable NASA/STScI public Roman S3 exposures".into()
        } else {
            "One or more epochs lack an official https://stpubdata.s3.amazonaws.com/roman/public/...asdf URI".into()
        },
    });

    // 3. Snapshot-bound STScI S3 verification receipt (always reported transparently!)
    let receipt_ok = fs::read(archive_dir.join("verification.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<VerificationReceipt>(&b).ok())
        .is_some_and(|r| {
            r.replay_passed
                && r.epochs_replayed > 0
                && r.profile_digest == canonical_digest
                && !r.catalog_digest.is_empty()
                && r.catalog_digest == manifest.catalog_digest
                && !r.snapshot_digest.is_empty()
                && r.snapshot_digest == manifest.snapshot_digest
        });
    checks.push(GuardrailCheck {
        name: "stsci_replay_receipt".into(),
        passed: receipt_ok || !require_verified_receipt,
        measured: if receipt_ok {
            "valid snapshot-bound receipt".into()
        } else if !require_verified_receipt {
            "UNVERIFIED DRY-RUN (--allow-unverified)".into()
        } else {
            "missing or stale verification.json".into()
        },
        threshold: "valid verification.json matching snapshot_digest".into(),
        detail: if receipt_ok {
            "Archive carries a valid snapshot-bound STScI S3 replay receipt".into()
        } else if !require_verified_receipt {
            "WARNING: Exported as UNVERIFIED LOCAL DRY-RUN ONLY; run `verify --archive <dir> --replay 1 --write-receipt` before submitting to NASA/ExoFOP".into()
        } else {
            "Run `verify --archive <dir> --replay 1 --write-receipt` (or pass --allow-unverified for a marked dry-run draft)".into()
        },
    });

    // 4. Valid celestial coordinates
    let coords_ok = dossier.ra_deg.is_finite()
        && dossier.dec_deg.is_finite()
        && (dossier.ra_deg.abs() > 1e-6 || dossier.dec_deg.abs() > 1e-6)
        && (0.0..=360.0).contains(&dossier.ra_deg)
        && (-90.0..=90.0).contains(&dossier.dec_deg);
    checks.push(GuardrailCheck {
        name: "valid_sky_coordinates".into(),
        passed: coords_ok,
        measured: format!("RA={:.6}, Dec={:.6}", dossier.ra_deg, dossier.dec_deg),
        threshold: "valid non-zero J2000 ICRS coordinates".into(),
        detail: if coords_ok {
            format!("Resolved J2000 coordinates {}", dossier.j2000_coord)
        } else {
            "Missing or invalid sky coordinates; WCS solution required for observatory follow-up"
                .into()
        },
    });

    // 5. Vetting status == PASS (including archive-wide BLENDED_BINARY & EPOCH_SYSTEMATIC vetoes!)
    let vetting_ok = effective_vetting == "PASS";
    checks.push(GuardrailCheck {
        name: "vetting_pass".into(),
        passed: vetting_ok,
        measured: effective_vetting.clone(),
        threshold: "PASS".into(),
        detail: if vetting_ok {
            "Passed centroid, archive-wide blend, and epoch-systematic vetoes".into()
        } else {
            format!("Signal rejected by automated vetting ({effective_vetting})")
        },
    });

    // 5b. Observational confidence == HIGH (never export MEDIUM/LOW/VETOED candidates to portals)
    let confidence_ok = effective_confidence.eq_ignore_ascii_case("HIGH");
    checks.push(GuardrailCheck {
        name: "confidence_high".into(),
        passed: confidence_ok,
        measured: effective_confidence.clone(),
        threshold: "HIGH".into(),
        detail: if confidence_ok {
            "Passed authoritative det-v8 HIGH observational confidence boundary".into()
        } else {
            format!("Candidate is rated {effective_confidence}; only HIGH-confidence discoveries qualify for external submission")
        },
    });

    // 6. Centroid stability during event
    let centroid_ok = dossier.event_centroid_shift_px.is_finite()
        && dossier.event_centroid_shift_px <= MAX_CENTROID_SHIFT_PX;
    checks.push(GuardrailCheck {
        name: "centroid_stability".into(),
        passed: centroid_ok,
        measured: format!("{:.3} px", dossier.event_centroid_shift_px),
        threshold: format!("<= {:.2} px", MAX_CENTROID_SHIFT_PX),
        detail: if centroid_ok {
            "In-event photocenter stayed tightly centered on the target star".into()
        } else {
            "Significant centroid shift indicates likely background blend or eclipsing binary"
                .into()
        },
    });

    // 7. Verified NOT already a known variable/eclipsing star (distinguishes failed/unchecked catalogs!)
    let known_vsx = dossier
        .vsx
        .as_ref()
        .filter(|v| v.sep_arcsec <= 1.5)
        .map(|v| format!("VSX {} ({})", v.name, v.var_type));
    let known_gaia_var = dossier
        .gaia_dr3
        .as_ref()
        .filter(|g| {
            g.sep_arcsec <= 0.5
                && g.phot_variable_flag
                    .as_deref()
                    .is_some_and(|f| f.eq_ignore_ascii_case("VARIABLE"))
        })
        .map(|g| format!("Gaia DR3 {} VARIABLE", g.source_id));
    let has_catalog_errors = !catalog_check_errors.is_empty();
    let not_known_var = known_vsx.is_none()
        && known_gaia_var.is_none()
        && !has_catalog_errors
        && catalog_checked_clean;
    checks.push(GuardrailCheck {
        name: "not_known_variable_star".into(),
        passed: not_known_var,
        measured: if let Some(m) = known_vsx.or(known_gaia_var) {
            m
        } else if has_catalog_errors {
            format!("catalog error ({})", catalog_check_errors.join("; "))
        } else if !catalog_checked_clean {
            "unchecked (no clean crossmatch registry)".into()
        } else {
            "verified no known variable match".into()
        },
        threshold: "clean Gaia DR3 + VSX crossmatch with no variable match".into(),
        detail: if not_known_var {
            "Verified against Gaia DR3 & AAVSO VSX: target is not a known variable star".into()
        } else if has_catalog_errors {
            format!(
                "External catalog lookup failed ({}); refusing to treat failed lookup as novel",
                catalog_check_errors.join("; ")
            )
        } else if !catalog_checked_clean {
            "Target has not been cleanly cross-matched against Gaia DR3 & AAVSO VSX yet; run `crossmatch --archive <dir>` or pass `--enrich`".into()
        } else {
            "Target matches an already-cataloged stellar variable; do not submit as novel candidate"
                .into()
        },
    });

    let clean_epochs = dossier
        .light_curve
        .iter()
        .filter(|pt| pt.dq_clean_primary)
        .count();

    let mut ephemeris: Option<SubmissionEphemeris> = None;

    match track {
        SubmissionTrack::Exoplanet => {
            checks.push(GuardrailCheck {
                name: "minimum_clean_epochs".into(),
                passed: clean_epochs >= MIN_EXOPLANET_CLEAN_EPOCHS,
                measured: format!("{clean_epochs} clean epochs"),
                threshold: format!(">= {MIN_EXOPLANET_CLEAN_EPOCHS}"),
                detail: if clean_epochs >= MIN_EXOPLANET_CLEAN_EPOCHS {
                    "Sufficient DQ-clean epochs for robust model fitting".into()
                } else {
                    format!(
                        "Need at least {MIN_EXOPLANET_CLEAN_EPOCHS} DQ-clean exposures (have {clean_epochs})"
                    )
                },
            });

            if dossier.classification == "microlensing_planet_candidate" {
                let base_ok = dossier.time_span_hours >= MIN_MICROLENSING_BASELINE_HOURS;
                checks.push(GuardrailCheck {
                    name: "microlensing_baseline".into(),
                    passed: base_ok,
                    measured: format!("{:.2} h", dossier.time_span_hours),
                    threshold: format!(">= {:.1} h", MIN_MICROLENSING_BASELINE_HOURS),
                    detail: if base_ok {
                        "Multi-day baseline established for Paczynski lensing fit".into()
                    } else {
                        format!(
                            "Observation window ({:.2} h) is too short; need >= {:.1} h to establish lensing baseline",
                            dossier.time_span_hours, MIN_MICROLENSING_BASELINE_HOURS
                        )
                    },
                });

                let ml = dossier.planet_analysis.microlensing.as_ref();
                let ml_ok = ml.is_some_and(|m| {
                    m.a_max >= 1.10
                        && m.delta_chi2 >= 50.0
                        && m.outside_chi2_red <= 2.5
                        && m.anomaly_duration_hr.is_some_and(|d| d > 0.0)
                        && m.anomaly_snr >= MIN_MICROLENSING_ANOMALY_SNR
                });
                checks.push(GuardrailCheck {
                    name: "planetary_microlensing_anomaly".into(),
                    passed: ml_ok,
                    measured: ml.map_or_else(
                        || "no microlensing fit".into(),
                        |m| {
                            format!(
                                "Amax={:.2}, dChi2={:.1}, outChi2={:.2}, anomSNR={:.1}, anomDur={:?}h",
                                m.a_max, m.delta_chi2, m.outside_chi2_red, m.anomaly_snr, m.anomaly_duration_hr
                            )
                        },
                    ),
                    threshold: format!(
                        "Amax>=1.10, dChi2>=50, outChi2<=2.5, anomDur>0, anomSNR>={:.1}",
                        MIN_MICROLENSING_ANOMALY_SNR
                    ),
                    detail: if ml_ok {
                        "Robust Paczynski lensing curve with coherent multi-epoch planetary anomaly".into()
                    } else {
                        "Requires high-significance Paczynski fit plus coherent planetary caustic anomaly".into()
                    },
                });

                if let Some(m) = ml {
                    ephemeris = Some(SubmissionEphemeris {
                        signal_channel: "microlensing_planet".into(),
                        period_hr: None,
                        period_days: None,
                        t_mid_hr: Some((m.t0_hr * 10000.0).round() / 10000.0),
                        duration_hr: None,
                        depth_ppm: None,
                        bls_snr: None,
                        distinct_transit_events: None,
                        odd_even_ratio: None,
                        lens_a_max: Some((m.a_max * 1000.0).round() / 1000.0),
                        lens_t_e_hr: Some((m.t_e_hr * 1000.0).round() / 1000.0),
                        lens_delta_chi2: Some((m.delta_chi2 * 10.0).round() / 10.0),
                        anomaly_snr: Some((m.anomaly_snr * 100.0).round() / 100.0),
                        anomaly_duration_hr: m
                            .anomaly_duration_hr
                            .map(|d| (d * 1000.0).round() / 1000.0),
                    });
                }
            } else {
                // Default exoplanet transit track
                let cls_ok = dossier.classification == "transit_candidate";
                checks.push(GuardrailCheck {
                    name: "planetary_classification".into(),
                    passed: cls_ok,
                    measured: dossier.classification.clone(),
                    threshold: "transit_candidate or microlensing_planet_candidate".into(),
                    detail: if cls_ok {
                        "Classified as a vetted transit candidate".into()
                    } else {
                        format!(
                            "Classification '{}' is not a planetary candidate",
                            dossier.classification
                        )
                    },
                });

                let base_ok = dossier.time_span_hours >= MIN_TRANSIT_BASELINE_HOURS;
                checks.push(GuardrailCheck {
                    name: "transit_baseline_hours".into(),
                    passed: base_ok,
                    measured: format!("{:.2} h", dossier.time_span_hours),
                    threshold: format!(">= {:.1} h (3 days)", MIN_TRANSIT_BASELINE_HOURS),
                    detail: if base_ok {
                        "Multi-day time baseline established".into()
                    } else {
                        format!(
                            "Baseline ({:.2} h) is too short for observatory submission; wait for >= {:.1} h of Roman cadence",
                            dossier.time_span_hours, MIN_TRANSIT_BASELINE_HOURS
                        )
                    },
                });

                let tr = dossier.planet_analysis.transit.as_ref();
                let regime_ok = tr.is_some_and(|t| {
                    matches!(
                        t.regime.as_str(),
                        "terrestrial" | "sub_neptune" | "neptune" | "jupiter"
                    ) && t.depth > 0.0
                        && t.depth <= MAX_TRANSIT_DEPTH_FRAC
                });
                checks.push(GuardrailCheck {
                    name: "planetary_transit_regime_and_depth".into(),
                    passed: regime_ok,
                    measured: tr.map_or_else(
                        || "no transit fit".into(),
                        |t| format!("regime={}, depth={:.0} ppm", t.regime, t.depth * 1e6),
                    ),
                    threshold: format!(
                        "planetary regime & depth <= {:.0} ppm",
                        MAX_TRANSIT_DEPTH_FRAC * 1e6
                    ),
                    detail: if regime_ok {
                        "Transit depth and radius ratio fall in planetary regime".into()
                    } else {
                        "Missing planetary transit fit or depth exceeds 5% eclipsing-binary limit"
                            .into()
                    },
                });

                let snr_ok = tr.is_some_and(|t| {
                    t.bls_snr >= MIN_TRANSIT_BLS_SNR
                        && t.valid_in_transit >= MIN_VALID_IN_TRANSIT_POINTS
                });
                checks.push(GuardrailCheck {
                    name: "transit_significance_and_sampling".into(),
                    passed: snr_ok,
                    measured: tr.map_or_else(
                        || "SNR=0, in_transit=0".into(),
                        |t| format!("SNR={:.2}, in_transit={}", t.bls_snr, t.valid_in_transit),
                    ),
                    threshold: format!(
                        "SNR >= {:.1} and valid_in_transit >= {}",
                        MIN_TRANSIT_BLS_SNR, MIN_VALID_IN_TRANSIT_POINTS
                    ),
                    detail: if snr_ok {
                        "High-significance BLS detection with well-sampled transit window".into()
                    } else {
                        "Transit SNR or in-transit sample count below observatory submission threshold".into()
                    },
                });

                let distinct_events = tr
                    .and_then(|t| {
                        t.period_hr.map(|p| {
                            count_distinct_transit_events(dossier, t.t_mid_hr, p, t.duration_hr)
                        })
                    })
                    .unwrap_or(0);
                let period_ok = tr.is_some_and(|t| {
                    t.period_hr.is_some_and(|p| p >= 2.0)
                        && distinct_events >= MIN_DISTINCT_TRANSIT_EVENTS
                });
                checks.push(GuardrailCheck {
                    name: "repeating_transit_ephemeris".into(),
                    passed: period_ok,
                    measured: format!(
                        "period={:?}h, distinct_transits={distinct_events}",
                        tr.and_then(|t| t.period_hr)
                    ),
                    threshold: format!(
                        "period >= 2.0 h and >= {MIN_DISTINCT_TRANSIT_EVENTS} distinct observed transits"
                    ),
                    detail: if period_ok {
                        format!("Confirmed {distinct_events} distinct repeating transit events")
                    } else {
                        format!(
                            "Requires >= {MIN_DISTINCT_TRANSIT_EVENTS} distinct repeating transits (observed {distinct_events}); single-window dips cannot be submitted"
                        )
                    },
                });

                let odd_even_ok =
                    tr.is_none_or(|t| t.odd_even_ratio.is_none_or(|r| (0.65..=1.54).contains(&r)));
                checks.push(GuardrailCheck {
                    name: "odd_even_depth_parity".into(),
                    passed: odd_even_ok,
                    measured: tr
                        .and_then(|t| t.odd_even_ratio)
                        .map_or_else(|| "n/a".into(), |r| format!("{r:.3}")),
                    threshold: "0.65 <= odd/even <= 1.54".into(),
                    detail: if odd_even_ok {
                        "Odd and even transit depths are statistically consistent".into()
                    } else {
                        "Asymmetric odd/even depths indicate a likely period-doubled eclipsing binary".into()
                    },
                });

                if let Some(t) = tr {
                    ephemeris = Some(SubmissionEphemeris {
                        signal_channel: "periodic_transit".into(),
                        period_hr: t.period_hr.map(|p| (p * 10000.0).round() / 10000.0),
                        period_days: t
                            .period_hr
                            .map(|p| ((p / 24.0) * 100000.0).round() / 100000.0),
                        t_mid_hr: Some((t.t_mid_hr * 10000.0).round() / 10000.0),
                        duration_hr: Some((t.duration_hr * 10000.0).round() / 10000.0),
                        depth_ppm: Some((t.depth * 1e6).round()),
                        bls_snr: Some((t.bls_snr * 100.0).round() / 100.0),
                        distinct_transit_events: Some(distinct_events),
                        odd_even_ratio: t.odd_even_ratio.map(|r| (r * 1000.0).round() / 1000.0),
                        lens_a_max: None,
                        lens_t_e_hr: None,
                        lens_delta_chi2: None,
                        anomaly_snr: None,
                        anomaly_duration_hr: None,
                    });
                }
            }
        }
        SubmissionTrack::Variable => {
            checks.push(GuardrailCheck {
                name: "minimum_clean_epochs".into(),
                passed: clean_epochs >= MIN_VARIABLE_CLEAN_EPOCHS,
                measured: format!("{clean_epochs} clean epochs"),
                threshold: format!(">= {MIN_VARIABLE_CLEAN_EPOCHS}"),
                detail: if clean_epochs >= MIN_VARIABLE_CLEAN_EPOCHS {
                    "Sufficient DQ-clean epochs for variable star reporting".into()
                } else {
                    format!(
                        "Need >= {MIN_VARIABLE_CLEAN_EPOCHS} clean epochs (have {clean_epochs})"
                    )
                },
            });
            let base_ok = dossier.time_span_hours >= MIN_VARIABLE_BASELINE_HOURS;
            checks.push(GuardrailCheck {
                name: "variable_baseline_hours".into(),
                passed: base_ok,
                measured: format!("{:.2} h", dossier.time_span_hours),
                threshold: format!(">= {:.1} h", MIN_VARIABLE_BASELINE_HOURS),
                detail: if base_ok {
                    "Sufficient time span for variable star characterization".into()
                } else {
                    format!(
                        "Need >= {:.1} h baseline for AAVSO VSX submission (have {:.2} h)",
                        MIN_VARIABLE_BASELINE_HOURS, dossier.time_span_hours
                    )
                },
            });
            let var_ok = dossier.amplitude_mag >= 0.05 && dossier.var_chi2_red >= 10.0;
            checks.push(GuardrailCheck {
                name: "variable_amplitude_and_chi2".into(),
                passed: var_ok,
                measured: format!(
                    "amp={:.3} mag, chi2_red={:.1}",
                    dossier.amplitude_mag, dossier.var_chi2_red
                ),
                threshold: "amp >= 0.05 mag and chi2_red >= 10.0".into(),
                detail: if var_ok {
                    "Clear astrophysical stellar variability above photometric noise".into()
                } else {
                    "Variability amplitude or reduced chi-squared too low for VSX submission".into()
                },
            });
        }
    }

    Ok(GuardrailEvaluation {
        checks,
        ephemeris,
        accepted_uris,
        effective_vetting,
        receipt_ok,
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

struct StageGuard(Option<PathBuf>);
impl Drop for StageGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = fs::remove_dir_all(p);
        }
    }
}

fn render_light_curve_csv(dossier: &ObjectDossier) -> String {
    let mut csv = String::from(
        "epoch_idx,obs_id,start_time_utc,hours_since_start,rel_flux,rel_err,ab_mag,dx_px,dy_px,dq_clean,aperture\n",
    );
    for pt in &dossier.light_curve {
        csv.push_str(&format!(
            "{},{},{},{:.5},{:.6},{:.6},{:.3},{:.4},{:.4},{},{}\n",
            pt.epoch_idx,
            pt.obs_id,
            pt.start_time,
            pt.hours,
            pt.rel_flux_primary,
            pt.rel_err_primary,
            pt.ab_mag_primary,
            pt.dx_px,
            pt.dy_px,
            pt.dq_clean_primary,
            dossier.aperture_used
        ));
    }
    csv
}

fn render_submission_markdown(pkt: &SubmissionPacket) -> String {
    let mut md = String::new();
    if pkt.unverified_draft {
        md.push_str(
            "> **WARNING: UNVERIFIED LOCAL DRY-RUN DRAFT — DO NOT SUBMIT TO NASA/EXOFOP.**\n",
        );
        md.push_str("> Exported with `--allow-unverified` without a snapshot-bound STScI S3 replay receipt.\n\n");
    }
    md.push_str(&format!(
        "# Roman Space Telescope Candidate Submission Report: {}\n\n",
        pkt.candidate_id
    ));
    md.push_str(&format!(
        "- **Track:** `{}` ({})\n",
        pkt.track, pkt.recommended_portal
    ));
    md.push_str(&format!(
        "- **J2000 Coordinates (ICRS):** `{}` (`RA = {:.7} deg`, `Dec = {:.7} deg`)\n",
        pkt.j2000_coord, pkt.ra_deg, pkt.dec_deg
    ));
    md.push_str(&format!(
        "- **Instrument / Filter:** Roman WFI `{}` / `{}` (aperture `{}`)\n",
        pkt.detector.as_deref().unwrap_or("WFI"),
        pkt.filter.as_deref().unwrap_or("F146"),
        pkt.aperture_used
    ));
    md.push_str(&format!(
        "- **Brightness & Vetting:** `AB = {:.2} mag`, `amp = {:.3} mag`, `vetting = {}`, `event_centroid_shift = {:.3} px`\n",
        pkt.median_ab_mag, pkt.amplitude_mag, pkt.vetting_status, pkt.event_centroid_shift_px
    ));
    md.push_str(&format!(
        "- **Observation Span:** `{} / {}` DQ-clean epochs spanning `{:.2} hours`\n",
        pkt.clean_epochs, pkt.total_epochs, pkt.time_span_hours
    ));
    if let Some(ref g) = pkt.gaia_dr3_source_id {
        md.push_str(&format!("- **Gaia DR3:** `{g}`\n"));
    }
    if let Some(ref tm) = pkt.two_mass_designation {
        md.push_str(&format!("- **2MASS:** `{tm}`\n"));
    }
    md.push('\n');

    if let Some(ref eph) = pkt.ephemeris {
        md.push_str("## Signal Ephemeris\n\n| Parameter | Value |\n|---|---|\n");
        md.push_str(&format!("| Channel | `{}` |\n", eph.signal_channel));
        if let Some(p) = eph.period_days {
            md.push_str(&format!(
                "| Period | `{p:.5} d` (`{:.4} h`) |\n",
                eph.period_hr.unwrap_or(p * 24.0)
            ));
        }
        if let Some(t0) = eph.t_mid_hr {
            md.push_str(&format!(
                "| Mid-time (`t0`) | `{t0:.4} h` since epoch 0 |\n"
            ));
        }
        if let Some(dur) = eph.duration_hr {
            md.push_str(&format!("| Duration | `{dur:.4} h` |\n"));
        }
        if let Some(ppm) = eph.depth_ppm {
            md.push_str(&format!("| Depth | `{ppm:.0} ppm` |\n"));
        }
        if let Some(snr) = eph.bls_snr {
            md.push_str(&format!("| BLS SNR | `{snr:.2}` |\n"));
        }
        if let Some(n) = eph.distinct_transit_events {
            md.push_str(&format!("| Distinct Observed Transits | `{n}` |\n"));
        }
        if let Some(oe) = eph.odd_even_ratio {
            md.push_str(&format!("| Odd/Even Depth Ratio | `{oe:.3}` |\n"));
        }
        if let Some(a) = eph.lens_a_max {
            md.push_str(&format!("| Peak Magnification (`A_max`) | `{a:.3}` |\n"));
        }
        if let Some(te) = eph.lens_t_e_hr {
            md.push_str(&format!("| Einstein Time (`t_E`) | `{te:.3} h` |\n"));
        }
        if let Some(asnr) = eph.anomaly_snr {
            md.push_str(&format!("| Planetary Anomaly SNR | `{asnr:.2}` |\n"));
        }
        md.push('\n');
    }

    md.push_str(
        "## Guardrail Checklist\n\n| Check | Status | Measured | Threshold |\n|---|---|---|---|\n",
    );
    for g in &pkt.guardrails {
        md.push_str(&format!(
            "| `{}` | {} | `{}` | `{}` |\n",
            g.name,
            if g.passed { "PASS" } else { "FAIL" },
            g.measured,
            g.threshold
        ));
    }

    md.push_str("\n## Cryptographic Archive Provenance (Reproducible from NASA STScI S3)\n\n");
    md.push_str(&format!(
        "- `profileVersion`: `{}`\n- `profileDigest`: `{}`\n- `catalogDigest`: `{}`\n- `snapshotDigest`: `{}`\n",
        pkt.profile_version, pkt.profile_digest, pkt.catalog_digest, pkt.snapshot_digest
    ));
    md.push_str(&format!(
        "- Official STScI S3 exposures archived: `{}`\n",
        pkt.source_uris.len()
    ));
    md.push_str("\n### Companion Files\n- `submission_packet.json` — Machine-readable metadata & ephemeris\n- `light_curve.csv` — Calibrated per-epoch photometry & centroids\n- `dossier.html` — Interactive visual proof dossier\n");
    md
}

/// Evaluates all submission guardrails for `query` across `archive_paths`, and ONLY if every
/// guardrail passes (and `out_dir` is `Some`), atomically exports the sanitized submission bundle.
pub fn export_submission_bundle(
    archive_paths: &[PathBuf],
    query: &str,
    out_dir: Option<&Path>,
    cfg: &SubmissionConfig,
) -> io::Result<SubmissionExportReport> {
    // Run lookup offline first, then explicitly run checked catalog enrichment when requested
    // so catalog errors are NEVER silently swallowed as "no variable match"!
    let mut lookup_cfg = cfg.lookup.clone();
    lookup_cfg.enrich_online = false;
    let mut dossier = lookup_object(archive_paths, query, &lookup_cfg)?;
    let raw_archive_dir = PathBuf::from(&dossier.archive_dir);
    let archive_dir = crate::blob::hydrate_shard_to_cache(
        &raw_archive_dir,
        Path::new("out/blob_cache"),
        cfg.lookup.allow_online_resolve,
    )?;

    let mut catalog_errors = Vec::new();
    let mut catalog_checked_clean =
        fs::read(archive_dir.join("analysis").join("candidate_registry.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<CandidateRegistry>(&b).ok())
            .is_some_and(|r| {
                r.catalog_errors == 0
                    && r.gaia_checked
                    && r.vsx_checked
                    && r.gaia_provider != "skipped"
                    && !r.catalog_digest.is_empty()
                    && r.catalog_digest == dossier.catalog_digest
                    && r.entries.iter().any(|e| {
                        e.star_id == dossier.star_id
                            && !e.novelty_status.starts_with("UNVERIFIED_")
                            && e.host_classification != "gaia_skipped"
                            && e.host_classification != "gaia_lookup_unavailable"
                    })
            });

    if cfg.lookup.enrich_online && (dossier.ra_deg.abs() > 1e-6 || dossier.dec_deg.abs() > 1e-6) {
        let (g, tm, v, errs) = query_catalogs_for_coord_checked(
            dossier.ra_deg,
            dossier.dec_deg,
            cfg.lookup.radius_arcsec,
        );
        if dossier.gaia_dr3.is_none() {
            dossier.gaia_dr3 = g;
        }
        if dossier.two_mass.is_none() {
            dossier.two_mass = tm;
        }
        if dossier.vsx.is_none() {
            dossier.vsx = v;
        }
        if errs.is_empty() {
            catalog_checked_clean = true;
        } else {
            catalog_errors = errs;
            catalog_checked_clean = false;
        }
    }

    let GuardrailEvaluation {
        checks: guardrails,
        ephemeris,
        accepted_uris: source_uris,
        effective_vetting,
        receipt_ok,
    } = evaluate_submission_guardrails(
        &dossier,
        &archive_dir,
        cfg.track,
        cfg.require_verified_receipt,
        cfg.lookup.aperture,
        catalog_checked_clean,
        &catalog_errors,
    )?;
    dossier.vetting_status = effective_vetting;

    let passed_checks = guardrails.iter().filter(|g| g.passed).count();
    let total_checks = guardrails.len();
    let blocking_reasons: Vec<String> = guardrails
        .iter()
        .filter(|g| !g.passed)
        .map(|g| format!("{}: {}", g.name, g.detail))
        .collect();
    let eligible = blocking_reasons.is_empty();

    if !eligible || out_dir.is_none() {
        return Ok(SubmissionExportReport {
            eligible,
            exported: false,
            track: cfg.track.as_str().to_string(),
            candidate_id: dossier.candidate_id,
            star_id: dossier.star_id,
            classification: dossier.classification,
            vetting_status: dossier.vetting_status,
            passed_checks,
            total_checks,
            blocking_reasons,
            guardrails,
            output_dir: out_dir.map(|p| p.display().to_string()),
            files_written: Vec::new(),
        });
    }

    let target_dir = out_dir.unwrap();
    let src_canon = fs::canonicalize(&archive_dir)?;
    let out_canon = canonicalize_maybe_missing(target_dir)?;
    if out_canon == src_canon
        || out_canon.starts_with(&src_canon)
        || src_canon.starts_with(&out_canon)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Submission output '{}' overlaps source archive '{}'",
                target_dir.display(),
                archive_dir.display()
            ),
        ));
    }

    if target_dir.exists() {
        let md = fs::symlink_metadata(target_dir)?;
        if md.file_type().is_symlink() || !md.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!(
                    "Submission output '{}' exists and is not a regular directory",
                    target_dir.display()
                ),
            ));
        }
        let is_non_empty = fs::read_dir(target_dir)?.next().is_some();
        if is_non_empty && !cfg.force {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!(
                    "Submission output '{}' is not empty; pass --force to overwrite an existing submission bundle",
                    target_dir.display()
                ),
            ));
        }
        if is_non_empty {
            for ent in fs::read_dir(target_dir)? {
                let ent = ent?;
                let smd = fs::symlink_metadata(ent.path())?;
                let name = ent.file_name().to_string_lossy().into_owned();
                if smd.file_type().is_symlink()
                    || !smd.is_file()
                    || !ALLOWED_SUBMISSION_FILES.contains(&name.as_str())
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!(
                            "Refusing to overwrite populated directory '{}' containing non-submission entry '{name}'",
                            target_dir.display()
                        ),
                    ));
                }
            }
        }
    }

    let sector_label = fs::read(archive_dir.join("contribution.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| {
            v.get("sectorId")
                .and_then(|s| s.as_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| {
            archive_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("roman_sector")
                .to_string()
        });
    // Strip local absolute archive path before rendering standalone HTML dossier!
    dossier.archive_dir = sector_label.clone();

    let clean_epochs = dossier
        .light_curve
        .iter()
        .filter(|pt| pt.dq_clean_primary)
        .count();
    let profile = ExtractionProfile::default();
    let profile_digest = profile.digest();
    let unverified_draft = !receipt_ok;
    let recommended_portal = if unverified_draft {
        "UNVERIFIED LOCAL DRY-RUN ONLY (run `verify --archive <dir> --replay 1 --write-receipt` before submitting)"
    } else {
        match cfg.track {
            SubmissionTrack::Exoplanet => {
                "NASA ExoFOP (https://exofop.ipac.caltech.edu/) / Research Notes of the AAS (RNAAS)"
            }
            SubmissionTrack::Variable => "AAVSO VSX (https://www.aavso.org/vsx/) / TNS",
        }
    }
    .to_string();

    let packet = SubmissionPacket {
        schema_version: 1,
        track: cfg.track.as_str().to_string(),
        unverified_draft,
        recommended_portal,
        candidate_id: dossier.candidate_id.clone(),
        j2000_coord: dossier.j2000_coord.clone(),
        ra_deg: dossier.ra_deg,
        dec_deg: dossier.dec_deg,
        star_id: dossier.star_id,
        sector_label,
        filter: dossier.filter.clone(),
        detector: dossier.detector.clone(),
        aperture_used: dossier.aperture_used.clone(),
        median_ab_mag: dossier.median_ab_mag,
        amplitude_mag: dossier.amplitude_mag,
        var_chi2_red: dossier.var_chi2_red,
        event_centroid_shift_px: dossier.event_centroid_shift_px,
        centroid_rms_px: dossier.centroid_rms_px,
        classification: dossier.classification.clone(),
        vetting_status: dossier.vetting_status.clone(),
        novelty_status: dossier.novelty_status.clone(),
        host_classification: dossier.host_classification.clone(),
        clean_epochs,
        total_epochs: dossier.light_curve.len(),
        time_span_hours: dossier.time_span_hours,
        gaia_dr3_source_id: dossier.gaia_dr3.as_ref().map(|g| g.source_id.clone()),
        two_mass_designation: dossier.two_mass.as_ref().map(|t| t.designation.clone()),
        ephemeris,
        profile_version: profile.algorithm_version,
        profile_digest,
        catalog_digest: dossier.catalog_digest.clone(),
        snapshot_digest: dossier.snapshot_digest.clone(),
        source_uris,
        guardrails: guardrails.clone(),
    };

    let parent = target_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let stage_dir = parent.join(format!(
        ".submit_stage_{}_{}_{}",
        dossier.star_id,
        std::process::id(),
        nanos
    ));
    let _ = fs::remove_dir_all(&stage_dir);
    let mut stage_guard = StageGuard(Some(stage_dir.clone()));
    fs::create_dir_all(&stage_dir)?;

    fs::write(
        stage_dir.join("submission_packet.json"),
        serde_json::to_vec_pretty(&packet).map_err(io::Error::other)?,
    )?;
    fs::write(
        stage_dir.join("light_curve.csv"),
        render_light_curve_csv(&dossier),
    )?;
    fs::write(
        stage_dir.join("REPORT.md"),
        render_submission_markdown(&packet),
    )?;
    fs::write(
        stage_dir.join("dossier.html"),
        render_dossier_html(&dossier),
    )?;

    if target_dir.exists() {
        let backup = parent.join(format!(
            ".submit_backup_{}_{}_{}",
            dossier.star_id,
            std::process::id(),
            nanos
        ));
        let _ = fs::remove_dir_all(&backup);
        fs::rename(target_dir, &backup)?;
        if let Err(e) = fs::rename(&stage_dir, target_dir) {
            let _ = fs::rename(&backup, target_dir);
            return Err(e);
        }
        stage_guard.0 = None;
        let _ = fs::remove_dir_all(&backup);
    } else {
        fs::rename(&stage_dir, target_dir)?;
        stage_guard.0 = None;
    }

    Ok(SubmissionExportReport {
        eligible: true,
        exported: true,
        track: cfg.track.as_str().to_string(),
        candidate_id: dossier.candidate_id,
        star_id: dossier.star_id,
        classification: dossier.classification,
        vetting_status: dossier.vetting_status,
        passed_checks,
        total_checks,
        blocking_reasons,
        guardrails,
        output_dir: Some(target_dir.display().to_string()),
        files_written: ALLOWED_SUBMISSION_FILES
            .iter()
            .map(|s| s.to_string())
            .collect(),
    })
}
