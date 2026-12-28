# Roman Star Analyzer

High-performance star counting, spectral color classification, and linear-flux aperture photometry engine in Rust for **Nancy Grace Roman Space Telescope** DeepZoom mosaics and calibrated **ASDF** science frames.

## Highlights

- **SIMD / ARM64 NEON detection kernel (`src/detect/`):**
  - `vld3q_u8` + `vmaxq_u8` RGB-to-luminance conversion and streaming 3-row `[1, 2, 1]` PSF smoothing with fused `0.0625` (`2⁻⁴`) power-of-two scaling.
  - Lock-free SIMD `f64` pair-sum (`p2`) 11-tap horizontal box blur + 16-row flat streaming vertical ring (two-pass background clipping and subtraction).
  - Adaptive per-cell (`64 × 64`) negative-half RMS noise floor, vectorized NEON 3×3 local peak bitmask, 4-axis ridge/diffraction-spike rejection, and L1-resident 64-bucket MSD radix sort.
  - Generation-stamped non-maximum suppression and local-annulus RGB color classification (`blue`, `white`, `warm`, `red`).
- **Fast DeepZoom tile I/O (`src/io/tiles.rs`, `src/io/jpeg.rs`):**
  - Supports sharded (`r000/0_0.jpg`) and flat (`0_0.jpg`) DeepZoom layouts, cached directory descriptors with `openat`, single-`read()` JPEG EOI (`0xFF 0xD9`) short-circuiting, and `libturbojpeg`.
- **Native Roman ASDF science reader (`src/io/asdf.rs`):**
  - Pure-Rust parser for Roman WFI L2 (`*_cal.asdf`) and L3 (`*_coadd.asdf`) binary blocks (uncompressed and `zlib`) with linear `f32` star detection and circular-aperture photometry (`r = 3 px`).

## Prerequisites

- Rust 1.80+
- `libturbojpeg` (`brew install jpeg-turbo` on macOS, `apt install libturbojpeg0-dev` on Debian/Ubuntu)

## Build

```bash
RUSTFLAGS="-C target-cpu=native" cargo build --release
```

## Usage

### 1. Count stars across a DeepZoom JPEG tile mosaic

```bash
./target/release/roman-star-analyzer count-tiles \
  --dir /path/to/tiles/milky-way-core/17 \
  --sensitivity balanced \
  --export-csv out/milky-way-tiles.csv \
  --export-json out/milky-way-summary.json
```

Sensitivity presets: `conservative` (`5.0σ`), `balanced` (`3.4σ`, default), `deep` (`2.3σ`).

### 2. Benchmark pure compute kernel or E2E throughput

```bash
# Pure star-detection compute (pre-decoded in RAM)
./target/release/roman-star-analyzer benchmark \
  --dir /path/to/tiles/milky-way-core/17 \
  --mode kernel --limit 2000 --repeats 4

# End-to-end (POSIX I/O + libturbojpeg + detection)
./target/release/roman-star-analyzer benchmark \
  --dir /path/to/tiles/milky-way-core/17 \
  --mode e2e --limit 10000
```

### 3. Inspect & count a calibrated Roman ASDF science frame

Roman public L2/L3 `.asdf` science frames are openly hosted on STScI's AWS S3 bucket (`https://stpubdata.s3.amazonaws.com/roman/public/`).

```bash
./target/release/roman-star-analyzer inspect-asdf frame_coadd.asdf
./target/release/roman-star-analyzer count-asdf frame_coadd.asdf --k-sigma 5.0 --export-csv out/stars.csv
```

## Verified Milky Way Core Census (`STScI-01M8S7KHFSSGZG3Y26GBBRKDS8`)

Across all **160,782 native L17 tiles** (`97,501 × 107,819 px`, 10.51 gigapixels, 6.80 GB):

| Preset | Total Stars | Bright | Peak Tile | Checksum |
|---|---:|---:|---:|---|
| Conservative (`5.0σ`) | 33,981,260 | 28,401,610 | 540 | `2954512881176` |
| Balanced (`3.4σ`) | 69,123,334 | 50,012,094 | 783 | `5425650370544` |
| Deep (`2.3σ`) | 103,142,684 | 59,281,261 | 1,009 | `7895818734054` |
