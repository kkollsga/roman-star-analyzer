use parquet::file::reader::{FileReader, SerializedFileReader};
use parquet::record::Field;
use parquet::schema::types::Type;
use serde::Serialize;
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::Arc;

#[derive(Debug, Clone, Serialize)]
pub struct CatalogStar {
    pub x: f64,
    pub y: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ra_deg: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dec_deg: Option<f64>,
    pub is_extended: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ParquetCatalogSummary {
    pub path: String,
    pub total_rows: usize,
    pub columns: Vec<String>,
    pub x_column: Option<String>,
    pub y_column: Option<String>,
    pub stars_with_xy: usize,
}

/// Reads an official STScI Roman L4 `*_cat.parquet` source catalog using column projection
/// (only decodes centroid/sky/morphology columns for >10x faster batch benchmarking).
pub fn load_parquet_catalog(path: &Path) -> io::Result<(ParquetCatalogSummary, Vec<CatalogStar>)> {
    let file = File::open(path)?;
    let reader = SerializedFileReader::new(file)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("Parquet error: {e}")))?;

    let meta = reader.metadata();
    let total_rows = meta.file_metadata().num_rows() as usize;
    let schema = meta.file_metadata().schema_descr();
    let columns: Vec<String> = schema
        .columns()
        .iter()
        .map(|c| c.name().to_string())
        .collect();

    let find_col = |cands: &[&str]| -> Option<String> {
        cands
            .iter()
            .find(|&&c| columns.iter().any(|col| col == c))
            .map(|&s| s.to_string())
    };

    let x_col =
        find_col(&["x_centroid", "x_psf", "x_centroid_win", "x", "xcentroid"]).or_else(|| {
            columns
                .iter()
                .find(|c| c.starts_with("x_centroid"))
                .cloned()
        });
    let y_col =
        find_col(&["y_centroid", "y_psf", "y_centroid_win", "y", "ycentroid"]).or_else(|| {
            columns
                .iter()
                .find(|c| c.starts_with("y_centroid"))
                .cloned()
        });
    let ra_col = find_col(&["ra_centroid", "ra_psf", "ra", "sky_centroid_ra"]);
    let dec_col = find_col(&["dec_centroid", "dec_psf", "dec", "sky_centroid_dec"]);
    let ext_col = find_col(&["is_extended"]);

    // Build a projected Parquet schema containing ONLY the 2-5 columns we actually need.
    let mut wanted: Vec<&str> = Vec::new();
    if let Some(ref s) = x_col {
        wanted.push(s.as_str());
    }
    if let Some(ref s) = y_col {
        wanted.push(s.as_str());
    }
    if let Some(ref s) = ra_col {
        wanted.push(s.as_str());
    }
    if let Some(ref s) = dec_col {
        wanted.push(s.as_str());
    }
    if let Some(ref s) = ext_col {
        wanted.push(s.as_str());
    }

    let proj_schema = if !wanted.is_empty() {
        let root_fields: Vec<Arc<Type>> = schema
            .root_schema()
            .get_fields()
            .iter()
            .filter(|f| wanted.contains(&f.name()))
            .cloned()
            .collect();
        if !root_fields.is_empty() {
            Type::group_type_builder(schema.root_schema().name())
                .with_fields(root_fields)
                .build()
                .ok()
        } else {
            None
        }
    } else {
        None
    };

    let mut stars = Vec::with_capacity(total_rows);
    if let (Some(ref xc), Some(ref yc)) = (&x_col, &y_col) {
        let iter = reader.get_row_iter(proj_schema).map_err(|e| {
            io::Error::new(io::ErrorKind::InvalidData, format!("Parquet iter: {e}"))
        })?;

        for row_res in iter {
            let row = row_res
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("Row err: {e}")))?;
            let mut xv = None;
            let mut yv = None;
            let mut rav = None;
            let mut decv = None;
            let mut ext = None;
            for (name, field) in row.get_column_iter() {
                if name == xc.as_str() {
                    xv = field_as_f64(field);
                } else if name == yc.as_str() {
                    yv = field_as_f64(field);
                } else if ra_col.as_deref() == Some(name.as_str()) {
                    rav = field_as_f64(field);
                } else if dec_col.as_deref() == Some(name.as_str()) {
                    decv = field_as_f64(field);
                } else if name == "is_extended" {
                    if let Field::Bool(b) = field {
                        ext = Some(*b);
                    }
                }
            }
            if let (Some(x), Some(y)) = (xv, yv) {
                if x.is_finite() && y.is_finite() {
                    stars.push(CatalogStar {
                        x,
                        y,
                        ra_deg: rav.filter(|v| v.is_finite()),
                        dec_deg: decv.filter(|v| v.is_finite()),
                        is_extended: ext,
                    });
                }
            }
        }
    }

    let summary = ParquetCatalogSummary {
        path: path.display().to_string(),
        total_rows,
        columns,
        x_column: x_col,
        y_column: y_col,
        stars_with_xy: stars.len(),
    };
    Ok((summary, stars))
}

fn field_as_f64(f: &Field) -> Option<f64> {
    match f {
        Field::Double(v) => Some(*v),
        Field::Float(v) => Some(*v as f64),
        Field::Int(v) => Some(*v as f64),
        Field::Long(v) => Some(*v as f64),
        _ => None,
    }
}
