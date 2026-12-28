use serde::{Deserialize, Serialize};
use std::path::Path;

/// Sensitivity preset controlling SNR threshold, minimum local contrast,
/// minimum smoothed peak luminance, and 4-axis ridge/spike rejection.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: &'static str,
    pub k_sigma: f32,
    pub min_delta: f32,
    pub min_peak: f32,
    pub ridge_ratio: f32,
}

impl Preset {
    pub const CONSERVATIVE: Self = Self {
        name: "conservative",
        k_sigma: 5.0,
        min_delta: 17.5,
        min_peak: 24.0,
        ridge_ratio: 0.20,
    };

    pub const BALANCED: Self = Self {
        name: "balanced",
        k_sigma: 3.4,
        min_delta: 10.5,
        min_peak: 14.0,
        ridge_ratio: 0.13,
    };

    pub const DEEP: Self = Self {
        name: "deep",
        k_sigma: 2.3,
        min_delta: 6.2,
        min_peak: 8.5,
        ridge_ratio: 0.07,
    };

    pub fn from_name(name: &str) -> Self {
        match name.to_ascii_lowercase().as_str() {
            "conservative" => Self::CONSERVATIVE,
            "deep" => Self::DEEP,
            _ => Self::BALANCED,
        }
    }
}

/// DeepZoom mosaic geometry (auto-loaded from `manifest.json` when present,
/// defaulting to Roman's 10.51 GP Milky Way Core mosaic).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MosaicGeometry {
    #[serde(default = "default_id")]
    pub id: String,
    #[serde(default = "default_width")]
    pub width: usize,
    #[serde(default = "default_height")]
    pub height: usize,
    #[serde(rename = "tileSize", default = "default_tile_size")]
    pub tile_size: usize,
    #[serde(default = "default_overlap")]
    pub overlap: usize,
}

fn default_id() -> String {
    "milky-way-core".to_string()
}
fn default_width() -> usize {
    97_501
}
fn default_height() -> usize {
    107_819
}
fn default_tile_size() -> usize {
    256
}
fn default_overlap() -> usize {
    1
}

impl Default for MosaicGeometry {
    fn default() -> Self {
        Self {
            id: default_id(),
            width: default_width(),
            height: default_height(),
            tile_size: default_tile_size(),
            overlap: default_overlap(),
        }
    }
}

impl MosaicGeometry {
    pub fn cols(&self) -> usize {
        self.width.div_ceil(self.tile_size)
    }

    pub fn rows(&self) -> usize {
        self.height.div_ceil(self.tile_size)
    }

    /// Loads `manifest.json` from the tile directory or its parent directory if present.
    pub fn load_near(tiles_dir: &Path) -> Self {
        let candidates = [
            tiles_dir.join("manifest.json"),
            tiles_dir
                .parent()
                .map(|p| p.join("manifest.json"))
                .unwrap_or_default(),
        ];
        for path in candidates {
            if let Ok(text) = std::fs::read_to_string(&path) {
                if let Ok(geom) = serde_json::from_str::<Self>(&text) {
                    if geom.width > 0 && geom.height > 0 && geom.tile_size > 0 {
                        return geom;
                    }
                }
            }
        }
        Self::default()
    }
}

/// Active interior content region of a decoded DeepZoom tile after overlap trimming.
#[derive(Debug, Clone, Copy)]
pub struct TileBounds {
    pub w: usize,
    pub h: usize,
    pub trim_left: usize,
    pub trim_top: usize,
    pub content_w: usize,
    pub content_h: usize,
}

impl TileBounds {
    pub fn from_tile(col: usize, row: usize, w: usize, h: usize, geom: &MosaicGeometry) -> Self {
        let trim_left = if col == 0 { 0 } else { geom.overlap };
        let trim_top = if row == 0 { 0 } else { geom.overlap };
        let content_w = geom
            .tile_size
            .min(geom.width.saturating_sub(col * geom.tile_size))
            .min(w.saturating_sub(trim_left));
        let content_h = geom
            .tile_size
            .min(geom.height.saturating_sub(row * geom.tile_size))
            .min(h.saturating_sub(trim_top));
        Self {
            w,
            h,
            trim_left,
            trim_top,
            content_w,
            content_h,
        }
    }
}
