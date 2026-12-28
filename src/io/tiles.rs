use crate::config::MosaicGeometry;
use std::ffi::CString;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

/// Coordinate & NUL-terminated basename of one DeepZoom tile on disk.
pub struct TileCoord {
    pub col: usize,
    pub row: usize,
    pub sharded: bool,
    pub name: CString,
}

/// Discovers available JPEG tiles in raster `(row, col)` order, supporting both
/// sharded (`r000/0_0.jpg`) and flat (`0_0.jpg`) DeepZoom directory layouts.
pub fn list_available_tiles(
    dir: &Path,
    geom: &MosaicGeometry,
    limit: usize,
) -> Vec<TileCoord> {
    let cols = geom.cols();
    let rows = geom.rows();
    let cap = if limit > 0 {
        limit.min(cols * rows)
    } else {
        cols * rows
    };
    let mut tiles = Vec::with_capacity(cap);

    // Try sharded `r000/`..`rNNN/` layout first.
    let mut found_sharded = false;
    for row in 0..rows {
        let Ok(entries) = fs::read_dir(dir.join(format!("r{row:03}"))) else {
            continue;
        };
        found_sharded = true;
        let suffix = format!("_{row}.jpg");
        let mut names: Vec<Option<CString>> = vec![None; cols];
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(col) = name
                .to_str()
                .and_then(|n| n.strip_suffix(&suffix))
                .and_then(|s| s.parse::<usize>().ok())
            else {
                continue;
            };
            if col < cols {
                if let Ok(cstr) = CString::new(name.into_encoded_bytes()) {
                    names[col] = Some(cstr);
                }
            }
        }
        for (col, name) in names.into_iter().enumerate() {
            if let Some(name) = name {
                tiles.push(TileCoord {
                    col,
                    row,
                    sharded: true,
                    name,
                });
                if limit > 0 && tiles.len() == limit {
                    return tiles;
                }
            }
        }
    }

    if found_sharded {
        return tiles;
    }

    // Fallback: flat `<col>_<row>.jpg` layout.
    if let Ok(entries) = fs::read_dir(dir) {
        let mut flat = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(s) = name.to_str() else { continue };
            let Some(stem) = s.strip_suffix(".jpg") else {
                continue;
            };
            let Some((c_str, r_str)) = stem.split_once('_') else {
                continue;
            };
            let (Ok(col), Ok(row)) = (c_str.parse::<usize>(), r_str.parse::<usize>()) else {
                continue;
            };
            if col < cols && row < rows {
                if let Ok(cstr) = CString::new(name.into_encoded_bytes()) {
                    flat.push(TileCoord {
                        col,
                        row,
                        sharded: false,
                        name: cstr,
                    });
                }
            }
        }
        flat.sort_unstable_by_key(|t| (t.row, t.col));
        if limit > 0 {
            flat.truncate(limit);
        }
        return flat;
    }

    tiles
}

/// Per-worker reusable tile file reader using cached directory FDs + `openat`
/// on Unix and a single-`read()` JPEG EOI (`0xFF 0xD9`) short-circuit.
pub struct TileReader<'a> {
    dir: &'a Path,
    #[cfg(unix)]
    row_fd: Option<(usize, File)>,
    #[cfg(unix)]
    root_fd: Option<File>,
    bytes: Vec<u8>,
}

impl<'a> TileReader<'a> {
    pub fn new(dir: &'a Path) -> Self {
        Self {
            dir,
            #[cfg(unix)]
            row_fd: None,
            #[cfg(unix)]
            root_fd: None,
            bytes: vec![0u8; 131_072],
        }
    }

    #[cfg(unix)]
    fn open(&mut self, tc: &TileCoord) -> std::io::Result<File> {
        use std::os::fd::{AsRawFd, FromRawFd};
        extern "C" {
            fn openat(dir: i32, name: *const std::ffi::c_char, flags: i32, ...) -> i32;
        }
        #[cfg(target_os = "macos")]
        const O_CLOEXEC: i32 = 0x0100_0000;
        #[cfg(target_os = "linux")]
        const O_CLOEXEC: i32 = 0x0008_0000;
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        const O_CLOEXEC: i32 = 0;

        let dir_fd = if tc.sharded {
            if self.row_fd.as_ref().map(|r| r.0) != Some(tc.row) {
                self.row_fd = Some((
                    tc.row,
                    File::open(self.dir.join(format!("r{:03}", tc.row)))?,
                ));
            }
            self.row_fd.as_ref().unwrap().1.as_raw_fd()
        } else {
            if self.root_fd.is_none() {
                self.root_fd = Some(File::open(self.dir)?);
            }
            self.root_fd.as_ref().unwrap().as_raw_fd()
        };

        // SAFETY: `dir_fd` is an open directory descriptor and `tc.name` is NUL-terminated.
        let raw = unsafe { openat(dir_fd, tc.name.as_ptr(), O_CLOEXEC) };
        if raw < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(raw) })
    }

    #[cfg(not(unix))]
    fn open(&mut self, tc: &TileCoord) -> std::io::Result<File> {
        let name = tc.name.to_str().unwrap_or_default();
        if tc.sharded {
            File::open(self.dir.join(format!("r{:03}", tc.row)).join(name))
        } else {
            File::open(self.dir.join(name))
        }
    }

    /// Reads an entire JPEG tile into the reusable buffer. Stops immediately on
    /// JPEG EOI (`0xFF 0xD9`) to avoid a redundant second `read()` syscall for EOF.
    pub fn read(&mut self, tc: &TileCoord) -> std::io::Result<&[u8]> {
        let mut file = self.open(tc)?;
        let mut len = 0usize;
        loop {
            if len == self.bytes.len() {
                self.bytes.resize(len * 2, 0);
            }
            let n = file.read(&mut self.bytes[len..])?;
            if n == 0 {
                break;
            }
            len += n;
            if len >= 2 && self.bytes[len - 2] == 0xFF && self.bytes[len - 1] == 0xD9 {
                break;
            }
        }
        Ok(&self.bytes[..len])
    }
}
