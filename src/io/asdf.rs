use flate2::read::ZlibDecoder;
use serde::Serialize;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

const BLOCK_MAGIC: &[u8; 4] = b"\xD3BLK";

#[derive(Debug, Clone, Serialize)]
pub struct AsdfBlockInfo {
    pub index: usize,
    pub offset: u64,
    pub compression: String,
    pub allocated_size: u64,
    pub used_size: u64,
    pub data_size: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AsdfNdarrayMeta {
    pub name: String,
    pub source_block: usize,
    pub datatype: String,
    pub byteorder: String,
    pub shape: Vec<usize>,
}

/// Standard TAN (gnomonic) imaging WCS parsed from Roman ASDF `fitswcs_imaging`.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct AsdfWcs {
    pub crpix: [f64; 2],
    pub crval: [f64; 2],
    pub cdelt: [f64; 2],
    pub pc: [[f64; 2]; 2],
}

impl AsdfWcs {
    /// Converts 0-indexed pixel coordinates `(x, y)` into `(ra_deg, dec_deg)` via TAN gnomonic projection.
    pub fn pixel_to_sky(&self, x: f64, y: f64) -> (f64, f64) {
        let dx = x - self.crpix[0];
        let dy = y - self.crpix[1];
        let xi_deg = (self.pc[0][0] * dx + self.pc[0][1] * dy) * self.cdelt[0];
        let eta_deg = (self.pc[1][0] * dx + self.pc[1][1] * dy) * self.cdelt[1];

        let xi = xi_deg.to_radians();
        let eta = eta_deg.to_radians();
        let ra0 = self.crval[0].to_radians();
        let dec0 = self.crval[1].to_radians();

        let denom = dec0.cos() - eta * dec0.sin();
        let ra = ra0 + xi.atan2(denom);
        let dec = ((dec0.sin() + eta * dec0.cos()) * (ra - ra0).cos()).atan2(denom);

        let mut ra_deg = ra.to_degrees() % 360.0;
        if ra_deg < 0.0 {
            ra_deg += 360.0;
        }
        (ra_deg, dec.to_degrees())
    }

    /// Solid angle of one pixel in steradians (used to convert `MJy/sr` pixel sums into Janskys).
    pub fn pixel_area_sr(&self) -> f64 {
        let det = (self.pc[0][0] * self.pc[1][1] - self.pc[0][1] * self.pc[1][0]).abs();
        let det = if det > 0.0 { det } else { 1.0 };
        (self.cdelt[0].abs().to_radians()) * (self.cdelt[1].abs().to_radians()) * det
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AsdfMetadata {
    pub asdf_version: String,
    pub filter: Option<String>,
    pub model_tag: Option<String>,
    pub start_time: Option<String>,
    pub ra_v1: Option<f64>,
    pub dec_v1: Option<f64>,
    pub wcs: Option<AsdfWcs>,
    pub arrays: Vec<AsdfNdarrayMeta>,
    pub blocks: Vec<AsdfBlockInfo>,
}

/// Decoded 2D linear-flux science array + optional `err`, `weight`, `dq` planes + WCS
/// loaded from a Roman Space Telescope L2/L3 ASDF file.
pub struct AsdfScienceImage {
    pub width: usize,
    pub height: usize,
    pub filter: Option<String>,
    pub start_time: Option<String>,
    pub ra_v1: Option<f64>,
    pub dec_v1: Option<f64>,
    pub wcs: Option<AsdfWcs>,
    pub data: Vec<f32>,
    pub err: Option<Vec<f32>>,
    pub weight: Option<Vec<f32>>,
    pub dq: Option<Vec<u32>>,
}

/// Inspects an ASDF file's YAML tree and binary block table without loading
/// the full pixel buffers into memory.
pub fn inspect_asdf(path: &Path) -> io::Result<AsdfMetadata> {
    let mut file = File::open(path)?;
    let (yaml_text, first_block_offset) = read_asdf_header(&mut file)?;
    let blocks = scan_binary_blocks(&mut file, first_block_offset)?;
    let parsed = parse_yaml_summary(&yaml_text);

    Ok(AsdfMetadata {
        asdf_version: parsed.asdf_version,
        filter: parsed.filter,
        model_tag: parsed.model_tag,
        start_time: parsed.start_time,
        ra_v1: parsed.ra_v1,
        dec_v1: parsed.dec_v1,
        wcs: parsed.wcs,
        arrays: parsed.arrays,
        blocks,
    })
}

/// Loads the primary 2D `float32` science `data` plane (plus `err` in float32/float16,
/// `weight`, `dq`, `start_time`, and `wcs` when present) from a Roman L2/L3 ASDF file.
pub fn load_science_image(path: &Path) -> io::Result<AsdfScienceImage> {
    let mut file = File::open(path)?;
    let (yaml_text, first_block_offset) = read_asdf_header(&mut file)?;
    let blocks = scan_binary_blocks(&mut file, first_block_offset)?;
    let parsed = parse_yaml_summary(&yaml_text);

    // Prefer top-level `data` 2D float32 ndarray; fallback to first 2D float32 array.
    let target = parsed
        .arrays
        .iter()
        .find(|a| a.name == "data" && a.shape.len() == 2 && a.datatype == "float32")
        .or_else(|| {
            parsed
                .arrays
                .iter()
                .find(|a| a.shape.len() == 2 && a.datatype == "float32")
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "No 2D float32 science ndarray found in ASDF header",
            )
        })?;

    let height = target.shape[0];
    let width = target.shape[1];
    let data = decode_float_plane(&mut file, &blocks, target, width, height)?;

    let err = parsed
        .arrays
        .iter()
        .find(|a| {
            a.name == "err"
                && a.shape == [height, width]
                && (a.datatype == "float32" || a.datatype == "float16")
        })
        .and_then(|meta| decode_float_plane(&mut file, &blocks, meta, width, height).ok());

    let weight = parsed
        .arrays
        .iter()
        .find(|a| {
            a.name == "weight"
                && a.shape == [height, width]
                && (a.datatype == "float32" || a.datatype == "float16")
        })
        .and_then(|meta| decode_float_plane(&mut file, &blocks, meta, width, height).ok());

    let dq = parsed
        .arrays
        .iter()
        .find(|a| a.name == "dq" && a.shape == [height, width] && a.datatype == "uint32")
        .and_then(|meta| decode_u32_plane(&mut file, &blocks, meta, width, height).ok());

    Ok(AsdfScienceImage {
        width,
        height,
        filter: parsed.filter,
        start_time: parsed.start_time,
        ra_v1: parsed.ra_v1,
        dec_v1: parsed.dec_v1,
        wcs: parsed.wcs,
        data,
        err,
        weight,
        dq,
    })
}

fn decode_float_plane(
    file: &mut File,
    blocks: &[AsdfBlockInfo],
    meta: &AsdfNdarrayMeta,
    width: usize,
    height: usize,
) -> io::Result<Vec<f32>> {
    let blk = blocks.get(meta.source_block).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Referenced ASDF block {} out of range", meta.source_block),
        )
    })?;

    let elem_bytes = if meta.datatype == "float16" { 2 } else { 4 };
    let expected_bytes = width * height * elem_bytes;
    let raw_bytes = read_block_payload(file, blk)?;
    if raw_bytes.len() < expected_bytes {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!(
                "ASDF block {} has {} bytes, expected at least {}",
                blk.index,
                raw_bytes.len(),
                expected_bytes
            ),
        ));
    }

    let big_endian = meta.byteorder == "big";
    let mut out = Vec::with_capacity(width * height);
    if elem_bytes == 2 {
        for &arr in raw_bytes[..expected_bytes].as_chunks::<2>().0 {
            let bits = if big_endian {
                u16::from_be_bytes(arr)
            } else {
                u16::from_le_bytes(arr)
            };
            out.push(f16_bits_to_f32(bits));
        }
    } else {
        for &arr in raw_bytes[..expected_bytes].as_chunks::<4>().0 {
            let val = if big_endian {
                f32::from_be_bytes(arr)
            } else {
                f32::from_le_bytes(arr)
            };
            out.push(val);
        }
    }
    Ok(out)
}

fn decode_u32_plane(
    file: &mut File,
    blocks: &[AsdfBlockInfo],
    meta: &AsdfNdarrayMeta,
    width: usize,
    height: usize,
) -> io::Result<Vec<u32>> {
    let blk = blocks.get(meta.source_block).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Referenced ASDF block {} out of range", meta.source_block),
        )
    })?;
    let expected_bytes = width * height * 4;
    let raw_bytes = read_block_payload(file, blk)?;
    if raw_bytes.len() < expected_bytes {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "Truncated uint32 ASDF block",
        ));
    }
    let big_endian = meta.byteorder == "big";
    let mut out = Vec::with_capacity(width * height);
    for &arr in raw_bytes[..expected_bytes].as_chunks::<4>().0 {
        out.push(if big_endian {
            u32::from_be_bytes(arr)
        } else {
            u32::from_le_bytes(arr)
        });
    }
    Ok(out)
}

/// Converts IEEE-754 binary16 bits to `f32`.
#[inline]
fn f16_bits_to_f32(h: u16) -> f32 {
    let sign = ((h >> 15) as u32) << 31;
    let exp = ((h >> 10) & 0x1F) as u32;
    let mant = (h & 0x03FF) as u32;

    if exp == 0 {
        if mant == 0 {
            return f32::from_bits(sign);
        }
        // Subnormal half -> normal f32.
        let mut m = mant;
        let mut e = -14i32;
        while (m & 0x0400) == 0 {
            m <<= 1;
            e -= 1;
        }
        m &= 0x03FF;
        let f_exp = ((e + 127) as u32) << 23;
        return f32::from_bits(sign | f_exp | (m << 13));
    }
    if exp == 31 {
        let f_exp = 0xFFu32 << 23;
        return f32::from_bits(sign | f_exp | (mant << 13));
    }
    let f_exp = (exp + 112) << 23;
    f32::from_bits(sign | f_exp | (mant << 13))
}

fn read_asdf_header(file: &mut File) -> io::Result<(String, u64)> {
    file.seek(SeekFrom::Start(0))?;
    let mut buf = Vec::with_capacity(256 * 1024);
    let mut chunk = [0u8; 65_536];

    loop {
        let n = file.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        let search_start = buf.len().saturating_sub(4);
        buf.extend_from_slice(&chunk[..n]);

        if let Some(pos) = find_subslice(&buf[search_start..], BLOCK_MAGIC) {
            let block_offset = (search_start + pos) as u64;
            let yaml_text = String::from_utf8_lossy(&buf[..search_start + pos]).into_owned();
            return Ok((yaml_text, block_offset));
        }

        if buf.len() > 64 * 1024 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ASDF YAML header exceeded 64 MiB without encountering binary block magic",
            ));
        }
    }

    let yaml_text = String::from_utf8_lossy(&buf).into_owned();
    let eof = buf.len() as u64;
    Ok((yaml_text, eof))
}

fn scan_binary_blocks(file: &mut File, start_offset: u64) -> io::Result<Vec<AsdfBlockInfo>> {
    let file_len = file.metadata()?.len();
    let mut blocks = Vec::new();
    let mut pos = start_offset;
    let mut index = 0usize;

    while pos + 54 <= file_len {
        file.seek(SeekFrom::Start(pos))?;
        let mut magic = [0u8; 4];
        file.read_exact(&mut magic)?;
        if &magic != BLOCK_MAGIC {
            break;
        }

        let mut hlen_bytes = [0u8; 2];
        file.read_exact(&mut hlen_bytes)?;
        let header_size = u16::from_be_bytes(hlen_bytes) as u64;
        if header_size < 48 {
            break;
        }

        let mut hdr = vec![0u8; header_size as usize];
        file.read_exact(&mut hdr)?;

        let comp_raw = &hdr[4..8];
        let compression = comp_raw
            .iter()
            .copied()
            .take_while(|&b| b != 0)
            .map(|b| b as char)
            .collect::<String>();
        let compression = if compression.is_empty() {
            "none".to_string()
        } else {
            compression
        };

        let allocated_size = u64::from_be_bytes(hdr[8..16].try_into().unwrap());
        let used_size = u64::from_be_bytes(hdr[16..24].try_into().unwrap());
        let data_size = u64::from_be_bytes(hdr[24..32].try_into().unwrap());

        let payload_offset = pos + 6 + header_size;
        blocks.push(AsdfBlockInfo {
            index,
            offset: payload_offset,
            compression,
            allocated_size,
            used_size,
            data_size,
        });

        pos = payload_offset.saturating_add(allocated_size);
        index += 1;
    }

    Ok(blocks)
}

fn read_block_payload(file: &mut File, blk: &AsdfBlockInfo) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(blk.offset))?;
    let mut compressed = vec![0u8; blk.used_size as usize];
    file.read_exact(&mut compressed)?;

    match blk.compression.as_str() {
        "none" => Ok(compressed),
        "zlib" => {
            let mut dec = ZlibDecoder::new(compressed.as_slice());
            let mut out = Vec::with_capacity(blk.data_size as usize);
            dec.read_to_end(&mut out)?;
            Ok(out)
        }
        "lz4" => decompress_asdf_lz4(&compressed, blk.data_size as usize),
        other => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("Unsupported ASDF block compression '{other}'"),
        )),
    }
}

/// Decompresses ASDF `lz4` blocks (sequence of `[4-byte BE chunk_len][4-byte LE orig_len][lz4 block]`).
fn decompress_asdf_lz4(input: &[u8], expected_size: usize) -> io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(expected_size);
    let mut pos = 0usize;

    while pos < input.len() {
        if pos + 4 > input.len() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Truncated ASDF lz4 chunk header",
            ));
        }
        let chunk_len = u32::from_be_bytes(input[pos..pos + 4].try_into().unwrap()) as usize;
        pos += 4;
        if chunk_len < 4 || pos + chunk_len > input.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Invalid ASDF lz4 chunk length {chunk_len} at offset {pos}"),
            ));
        }
        let orig_len = u32::from_le_bytes(input[pos..pos + 4].try_into().unwrap()) as usize;
        let payload = &input[pos + 4..pos + chunk_len];
        let decoded = lz4_flex::block::decompress(payload, orig_len).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("LZ4 block decompression failed: {e}"),
            )
        })?;
        out.extend_from_slice(&decoded);
        pos += chunk_len;
    }

    Ok(out)
}

struct ParsedYaml {
    asdf_version: String,
    filter: Option<String>,
    model_tag: Option<String>,
    start_time: Option<String>,
    ra_v1: Option<f64>,
    dec_v1: Option<f64>,
    wcs: Option<AsdfWcs>,
    arrays: Vec<AsdfNdarrayMeta>,
}

fn parse_yaml_summary(yaml: &str) -> ParsedYaml {
    let mut asdf_version = String::new();
    let mut filter = None;
    let mut model_tag = None;
    let mut start_time = None;
    let mut ra_v1 = None;
    let mut dec_v1 = None;
    let mut wcs = None;
    let mut arrays = Vec::new();

    let lines: Vec<&str> = yaml.lines().collect();
    for (i, &line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("#ASDF ") {
            if asdf_version.is_empty() {
                asdf_version = rest.trim().to_string();
            }
        }
        if model_tag.is_none() && trimmed.starts_with("roman: !<") {
            if let Some(start) = trimmed.find("!<") {
                if let Some(end) = trimmed[start + 2..].find('>') {
                    model_tag = Some(trimmed[start + 2..start + 2 + end].to_string());
                }
            }
        }
        if start_time.is_none() && trimmed.starts_with("start_time:") {
            let val = trimmed["start_time:".len()..].trim();
            let iso = val
                .split_whitespace()
                .last()
                .unwrap_or("")
                .trim_matches('\'')
                .trim_matches('"');
            if iso.contains('T') && iso.len() >= 19 {
                start_time = Some(iso.to_string());
            }
        }
        if ra_v1.is_none() && trimmed.starts_with("ra_v1:") {
            ra_v1 = trimmed["ra_v1:".len()..].trim().parse::<f64>().ok();
        }
        if dec_v1.is_none() && trimmed.starts_with("dec_v1:") {
            dec_v1 = trimmed["dec_v1:".len()..].trim().parse::<f64>().ok();
        }
        if filter.is_none() {
            if let Some(idx) = trimmed.find("optical_element:") {
                let after = trimmed[idx + "optical_element:".len()..].trim();
                let val = after
                    .split([',', '}'])
                    .next()
                    .unwrap_or("")
                    .trim()
                    .trim_matches('\'')
                    .trim_matches('"');
                if !val.is_empty() && !val.starts_with('[') {
                    filter = Some(val.to_string());
                }
            }
        }

        if wcs.is_none() && trimmed.contains("fitswcs_imaging-") {
            wcs = parse_fitswcs_block(&lines[i + 1..]);
        }

        if trimmed.contains("!core/ndarray-") {
            let indent = line.len() - line.trim_start().len();
            let name = trimmed
                .split(':')
                .next()
                .unwrap_or("array")
                .trim()
                .trim_start_matches("- ")
                .to_string();

            let mut source_block = None;
            let mut datatype = String::new();
            let mut byteorder = "little".to_string();
            let mut shape = Vec::new();

            for &sub in lines.iter().skip(i + 1).take(12) {
                let sub_trim = sub.trim();
                if sub_trim.is_empty() || sub_trim.starts_with('#') {
                    continue;
                }
                let sub_indent = sub.len() - sub.trim_start().len();
                if sub_indent <= indent {
                    break;
                }
                if let Some(v) = sub_trim.strip_prefix("source:") {
                    source_block = v.trim().parse::<usize>().ok();
                } else if let Some(v) = sub_trim.strip_prefix("datatype:") {
                    datatype = v.trim().to_string();
                } else if let Some(v) = sub_trim.strip_prefix("byteorder:") {
                    byteorder = v.trim().to_string();
                } else if let Some(v) = sub_trim.strip_prefix("shape:") {
                    let inner = v.trim().trim_start_matches('[').trim_end_matches(']');
                    shape = inner
                        .split(',')
                        .filter_map(|s| s.trim().parse::<usize>().ok())
                        .collect();
                }
            }

            if let Some(sb) = source_block {
                arrays.push(AsdfNdarrayMeta {
                    name,
                    source_block: sb,
                    datatype,
                    byteorder,
                    shape,
                });
            }
        }
    }

    ParsedYaml {
        asdf_version,
        filter,
        model_tag,
        start_time,
        ra_v1,
        dec_v1,
        wcs,
        arrays,
    }
}

fn parse_f64_pair(s: &str) -> Option<[f64; 2]> {
    let inner = s.trim().trim_start_matches('[').trim_end_matches(']');
    let mut vals = inner
        .split(',')
        .filter_map(|v| v.trim().parse::<f64>().ok());
    Some([vals.next()?, vals.next()?])
}

fn parse_fitswcs_block(lines: &[&str]) -> Option<AsdfWcs> {
    let mut cdelt: Option<[f64; 2]> = None;
    let mut crpix: Option<[f64; 2]> = None;
    let mut crval: Option<[f64; 2]> = None;
    let mut pc = [[1.0f64, 0.0], [0.0, 1.0]];

    let mut i = 0usize;
    let max_scan = lines.len().min(45);
    while i < max_scan {
        let t = lines[i].trim();
        if t.starts_with("cdelt:") && i + 1 < max_scan {
            if let Some(rest) = lines[i + 1].trim().strip_prefix("data:") {
                cdelt = parse_f64_pair(rest);
            }
        } else if t.starts_with("crpix:") && i + 1 < max_scan {
            if let Some(rest) = lines[i + 1].trim().strip_prefix("data:") {
                crpix = parse_f64_pair(rest);
            }
        } else if t.starts_with("crval:") && i + 1 < max_scan {
            if let Some(rest) = lines[i + 1].trim().strip_prefix("data:") {
                crval = parse_f64_pair(rest);
            }
        } else if t.starts_with("pc:") && i + 3 < max_scan {
            if let Some(r0) = lines[i + 2].trim().strip_prefix("- ") {
                if let Some(r1) = lines[i + 3].trim().strip_prefix("- ") {
                    if let (Some(p0), Some(p1)) = (parse_f64_pair(r0), parse_f64_pair(r1)) {
                        pc = [p0, p1];
                    }
                }
            }
        }
        i += 1;
    }

    Some(AsdfWcs {
        crpix: crpix?,
        crval: crval?,
        cdelt: cdelt?,
        pc,
    })
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_asdf_block() {
        let dir = std::env::temp_dir();
        let path = dir.join("roman_star_analyzer_test_synthetic.asdf");

        let mut payload = Vec::new();
        for i in 0..(8 * 8) {
            payload.extend_from_slice(&(i as f32).to_le_bytes());
        }

        let yaml = "\
#ASDF 1.0.0
%YAML 1.1
--- !core/asdf-1.1.0
roman: !<asdf://stsci.edu/datamodels/roman/tags/wfi_mosaic-2.1.0>
  meta:
    instrument:
      optical_element: F146
  data: !core/ndarray-1.1.0
    source: 0
    datatype: float32
    byteorder: little
    shape: [8, 8]
...
";
        let mut bytes = yaml.as_bytes().to_vec();
        bytes.extend_from_slice(BLOCK_MAGIC);
        bytes.extend_from_slice(&48u16.to_be_bytes());
        bytes.extend_from_slice(&0u32.to_be_bytes()); // flags
        bytes.extend_from_slice(&[0u8; 4]); // raw compression
        bytes.extend_from_slice(&(payload.len() as u64).to_be_bytes()); // allocated
        bytes.extend_from_slice(&(payload.len() as u64).to_be_bytes()); // used
        bytes.extend_from_slice(&(payload.len() as u64).to_be_bytes()); // data_size
        bytes.extend_from_slice(&[0u8; 16]); // md5
        bytes.extend_from_slice(&payload);

        std::fs::write(&path, &bytes).unwrap();
        let img = load_science_image(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(img.width, 8);
        assert_eq!(img.height, 8);
        assert_eq!(img.filter.as_deref(), Some("F146"));
        assert_eq!(img.data.len(), 64);
        assert_eq!(img.data[17], 17.0);
    }
}
