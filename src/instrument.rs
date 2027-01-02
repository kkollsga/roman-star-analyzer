//! Structured, mission-agnostic telescope & instrument parameter profiles (`instruments/*.json`).
//!
//! Centralizes observatory-specific geometry, photometric scales, bandpass metadata, and
//! astrometric/ephemeris bounds so the core time-domain engine can be adapted to other
//! space or ground-based telescopes (e.g., JWST NIRCam, Euclid VIS, Vera Rubin LSST) without
//! scattering hardcoded constants across analysis modules.

use crate::archive::sha256_hex;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::Path;
use std::sync::OnceLock;

pub const INSTRUMENT_PROFILE_SCHEMA_VERSION: u32 = 1;
pub const EMBEDDED_ROMAN_WFI_JSON: &str = include_str!("../instruments/roman-wfi.json");

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectorGeometry {
    pub width_px: usize,
    pub height_px: usize,
    pub center_x: f64,
    pub center_y: f64,
    pub pixel_scale_arcsec: f64,
    pub default_pixel_area_sr: f64,
    pub detector_prefix: String,
    pub detector_count: usize,
    pub detectors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApertureRadiiPx {
    pub core: f64,
    pub nominal: f64,
    pub wide: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhotometryDefaults {
    pub aperture_radii_px: ApertureRadiiPx,
    pub min_sys_floor_frac: f32,
    pub saturated_core_min_area_px: usize,
    pub dq_saturated_bit: u32,
    pub centroid_pass_max_px: f32,
    pub centroid_warn_max_px: f32,
    pub empirical_noise_min_bin_stars: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RgbFilterTriplet {
    pub blue: String,
    pub green: String,
    pub red: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilterConfiguration {
    pub default_survey_filter: String,
    pub supported: Vec<String>,
    pub rgb_default: RgbFilterTriplet,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AstrometryDefaults {
    pub mpc_observatory_code: String,
    pub horizons_naif_id: String,
    pub observer_regime: String,
    pub geocentric_min_km: f64,
    pub geocentric_max_km: f64,
    pub catalog_match_radius_arcsec: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstrumentProfile {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub archive_format: String,
    pub default_s3_base_url: String,
    pub detector: DetectorGeometry,
    pub photometry: PhotometryDefaults,
    pub filters: FilterConfiguration,
    pub astrometry: AstrometryDefaults,
}

impl InstrumentProfile {
    /// Returns the built-in validated Nancy Grace Roman WFI profile embedded from
    /// `instruments/roman-wfi.json`.
    pub fn roman_wfi() -> &'static Self {
        static ROMAN: OnceLock<InstrumentProfile> = OnceLock::new();
        ROMAN.get_or_init(|| {
            let prof: InstrumentProfile = serde_json::from_str(EMBEDDED_ROMAN_WFI_JSON)
                .expect("embedded instruments/roman-wfi.json must parse cleanly");
            prof.validate()
                .expect("embedded instruments/roman-wfi.json must satisfy schema validation");
            prof
        })
    }

    /// Loads and validates an instrument profile from a JSON file on disk.
    pub fn load(path: &Path) -> io::Result<Self> {
        let raw = fs::read_to_string(path)?;
        Self::from_json_str(&raw)
    }

    /// Parses and validates an instrument profile from JSON text.
    pub fn from_json_str(raw: &str) -> io::Result<Self> {
        let prof: Self = serde_json::from_str(raw).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Invalid instrument profile JSON: {e}"),
            )
        })?;
        prof.validate()?;
        Ok(prof)
    }

    /// Validates geometric, photometric, filter, and astrometric invariants so invalid
    /// mission configs fail closed before touching any science data.
    pub fn validate(&self) -> io::Result<()> {
        let err = |msg: &str| io::Error::new(io::ErrorKind::InvalidInput, msg.to_string());
        if self.schema_version != INSTRUMENT_PROFILE_SCHEMA_VERSION {
            return Err(err(&format!(
                "Unsupported instrument profile schemaVersion {} (expected {INSTRUMENT_PROFILE_SCHEMA_VERSION})",
                self.schema_version
            )));
        }
        if self.id.trim().is_empty() || self.name.trim().is_empty() {
            return Err(err("Instrument id and name must be non-empty"));
        }
        if !matches!(self.archive_format.as_str(), "asdf" | "fits") {
            return Err(err(&format!(
                "Unsupported archiveFormat '{}' (expected 'asdf' or 'fits')",
                self.archive_format
            )));
        }
        let d = &self.detector;
        if d.width_px == 0 || d.height_px == 0 {
            return Err(err("Detector widthPx and heightPx must be > 0"));
        }
        if !d.pixel_scale_arcsec.is_finite() || d.pixel_scale_arcsec <= 0.0 {
            return Err(err("Detector pixelScaleArcsec must be finite and > 0"));
        }
        if !d.default_pixel_area_sr.is_finite() || d.default_pixel_area_sr <= 0.0 {
            return Err(err("Detector defaultPixelAreaSr must be finite and > 0"));
        }
        if d.detector_count == 0 || d.detectors.len() != d.detector_count {
            return Err(err(
                "Detector detectors list length must match non-zero detectorCount",
            ));
        }
        let ap = &self.photometry.aperture_radii_px;
        if !(ap.core.is_finite()
            && ap.nominal.is_finite()
            && ap.wide.is_finite()
            && ap.core > 0.0
            && ap.core < ap.nominal
            && ap.nominal < ap.wide)
        {
            return Err(err("Aperture radii must satisfy 0 < core < nominal < wide"));
        }
        if !self.photometry.min_sys_floor_frac.is_finite()
            || self.photometry.min_sys_floor_frac < 0.0
            || self.photometry.min_sys_floor_frac > 0.25
        {
            return Err(err("minSysFloorFrac must be in [0.0, 0.25]"));
        }
        if !(self.photometry.centroid_pass_max_px > 0.0
            && self.photometry.centroid_pass_max_px <= self.photometry.centroid_warn_max_px)
        {
            return Err(err(
                "centroidPassMaxPx must be > 0 and <= centroidWarnMaxPx",
            ));
        }
        if self.filters.supported.is_empty()
            || !self
                .filters
                .supported
                .contains(&self.filters.default_survey_filter)
        {
            return Err(err(
                "filters.defaultSurveyFilter must be present in filters.supported",
            ));
        }
        let a = &self.astrometry;
        if !(a.geocentric_min_km.is_finite()
            && a.geocentric_max_km.is_finite()
            && a.geocentric_min_km >= 0.0
            && a.geocentric_max_km > a.geocentric_min_km)
        {
            return Err(err(
                "astrometry geocentricMinKm/geocentricMaxKm must be finite with max > min >= 0",
            ));
        }
        if !a.catalog_match_radius_arcsec.is_finite() || a.catalog_match_radius_arcsec <= 0.0 {
            return Err(err(
                "astrometry.catalogMatchRadiusArcsec must be finite and > 0",
            ));
        }
        Ok(())
    }

    /// Deterministic SHA-256 provenance digest of this instrument profile.
    pub fn digest(&self) -> String {
        let canonical = serde_json::to_string(self).unwrap_or_default();
        sha256_hex(canonical.as_bytes())
    }

    /// Case-insensitive detector lookup returning the canonical detector name (e.g. `"WFI04"`).
    pub fn normalize_detector(&self, raw: &str) -> Option<String> {
        let needle = raw.trim().to_ascii_uppercase();
        self.detector
            .detectors
            .iter()
            .find(|d| d.eq_ignore_ascii_case(&needle))
            .cloned()
    }

    /// Case-insensitive filter lookup returning the canonical filter name (e.g. `"F146"`).
    pub fn normalize_filter(&self, raw: &str) -> Option<String> {
        let needle = raw.trim().to_ascii_uppercase();
        self.filters
            .supported
            .iter()
            .find(|f| f.eq_ignore_ascii_case(&needle))
            .cloned()
    }

    /// Computes exact pixel area in steradians from `pixel_scale_arcsec`.
    #[inline]
    pub fn computed_pixel_area_sr(&self) -> f64 {
        (self.detector.pixel_scale_arcsec / 206_264.806_247).powi(2)
    }
}
