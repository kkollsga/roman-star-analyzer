# Roman Star Analyzer

High-performance star counting, empirical PSF-subtraction photometry, streaming L2 time-series light-curve extraction, and self-contained Candidate Proof Packet generation in Rust for the **Nancy Grace Roman Space Telescope**.

## Highlights

- **DeepZoom Mosaic Pipeline (`count-tiles`, `benchmark`):**
  - ARM64 NEON `vld3q_u8` + `vmaxq_u8` luminance, fused `0.0625` streaming PSF, SIMD `f64` `p2` 11-tap horizontal box blur, NEON 3×3 peak mask, 64-bucket MSD radix sort, and `openat` + single-`read()` JPEG EOI short-circuiting.
  - Emits per-tile CSV heatmaps, 16-bin luminosity histograms, 12-bin color-index distributions, `8 × 8` Color–Magnitude Diagram grids, density percentiles, and top-dense tiles.
- **Calibrated Linear ASDF Science Engine (`inspect-asdf`, `count-asdf`, `compare-catalog`, `completeness`):**
  - Pure-Rust ASDF YAML + binary block reader supporting raw, `zlib`, and chunked `lz4` blocks (`float32`, `float16` `err`, `uint32` `dq`, `weight`, and exact FITS TAN-projection `wcs` for `(RA, Dec)` & `MJy/sr → AB mag`).
  - Builds an empirical `11 × 11` Roman PSF stamp from clean isolated stars, runs iterative 2-pass bilinear PSF-subtraction deblending, computes DAOFIND morphology (`fwhm_px`, `sharpness`, `roundness`, `psf_chi2`, `is_extended`), cross-matches against official STScI L4 `*_cat.parquet` catalogs, and runs artificial-star completeness tests.
- **Streaming L2 Time-Series & Candidate Proof Packets (`ingest-l2`):**
  - Streams multi-epoch L2 `.asdf` exposures directly from STScI's public AWS S3 bucket (`s3://stpubdata/roman/public/`), aligns dithers via bright-star offset voting, extracts forced PSF light curves with differential zero-point calibration, immediately deletes each ~210–330 MB raw `.asdf` file, and saves compact light curves plus ~40 KB self-contained **Proof Packets** (light curves, comparison stars, sub-pixel centroid-shift vetting, and `15 × 15` baseline / event / difference postage-stamp cutouts—zero refetching required).

## Build

```bash
RUSTFLAGS="-C target-cpu=native" cargo build --release
```

## CLI Quick Reference

```bash
# 1. DeepZoom mosaic census + heatmap + CMD analytics
./target/release/roman-star-analyzer count-tiles \
  --dir /path/to/tiles/milky-way-core/17 \
  --sensitivity balanced \
  --export-csv out/tiles.csv \
  --export-json out/summary.json

# 2. Linear ASDF 2-pass PSF photometry + AB magnitudes + RA/Dec
./target/release/roman-star-analyzer count-asdf frame_coadd.asdf \
  --k-sigma 5.0 --deblend-passes 2 --export-csv out/stars.csv

# 3. Cross-match against STScI L4 Parquet catalog & artificial-star completeness
./target/release/roman-star-analyzer compare-catalog \
  --asdf frame_coadd.asdf --catalog frame_cat.parquet --k-sigma 5.0 --deblend-passes 2
./target/release/roman-star-analyzer completeness frame_coadd.asdf --k-sigma 5.0

# 4. Stream L2 time-series exposures from S3 -> compact light curves + Proof Packets
./target/release/roman-star-analyzer ingest-l2 \
  --out out/lmc_run --top-candidates 12 \
  https://stpubdata.s3.amazonaws.com/roman/public/1018/L2/epoch1_cal.asdf \
  https://stpubdata.s3.amazonaws.com/roman/public/1018/L2/epoch2_cal.asdf
```
