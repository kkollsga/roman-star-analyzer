use parquet::file::reader::{FileReader, SerializedFileReader};
use parquet::record::Field;
use serde::Serialize;
use std::fs::File;
use std::io;
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
pub struct CatalogStar {
    pub x: f64,
    pub y: f64,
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

/// Reads an official STScI Roman L4 `*_cat.parquet` source catalog and extracts
/// `(x, y)` pixel centroids for cross-matching against detected stars.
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

    // Common Roman/photutils centroid column names in priority order.
    let x_candidates = [
        "x_centroid",
        "x_psf",
        "x_centroid_win",
        "x",
        "xcentroid",
    ];
    let y_candidates = [
        "y_centroid",
        "y_psf",
        "y_centroid_win",
        "y",
        "ycentroid",
    ];

    let x_col = x_candidates
        .iter()
        .find(|&&c| columns.iter().any(|col| col == c))
        .copied()
        .or_else(|| {
            columns
                .iter()
                .find(|c| c.starts_with("x_centroid"))
                .map(|s| s.as_str())
        });
    let y_col = y_candidates
        .iter()
        .find(|&&c| columns.iter().any(|col| col == c))
        .copied()
        .or_else(|| {
            columns
                .iter()
                .find(|c| c.starts_with("y_centroid"))
                .map(|s| s.as_str())
        });

    let mut stars = Vec::with_capacity(total_rows);
    if let (Some(xc), Some(yc)) = (x_col, y_col) {
        let iter = reader
            .get_row_iter(None)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("Parquet iter: {e}")))?;

        for row_res in iter {
            let row = row_res
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("Row err: {e}")))?;
            let mut xv = None;
            let mut yv = None;
            let mut ext = None;
            for (name, field) in row.get_column_iter() {
                if name == xc {
                    xv = field_as_f64(field);
                } else if name == yc {
                    yv = field_as_f64(field);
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
                        is_extended: ext,
                    });
                }
            }
        }
    }

    let x_column = x_col.map(str::to_string);
    let y_column = y_col.map(str::to_string);
    let summary = ParquetCatalogSummary {
        path: path.display().to_string(),
        total_rows,
        columns,
        x_column,
        y_column,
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
