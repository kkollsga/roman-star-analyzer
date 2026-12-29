# Roman Star Analyzer

[![CI](https://github.com/kkollsga/roman-star-analyzer/actions/workflows/ci.yml/badge.svg)](https://github.com/kkollsga/roman-star-analyzer/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

High-performance star counting, empirical PSF-subtraction photometry, **idempotent condensed L2 time-series archiving**, and exoplanet transit / gravitational microlensing analysis in Rust for the **Nancy Grace Roman Space Telescope**.

Designed to stream raw ~207–330 MB Roman L2/L3 `.asdf` science frames directly from STScI's public AWS S3 archive (`s3://stpubdata/roman/public/`), extract rich multi-aperture observables and aligned postage-stamp cutouts, discard raw frames immediately, and support **millisecond offline re-analysis** whenever detection or planet-fitting algorithms evolve.

---

## Key Capabilities

### 1. Condensed Incremental L2 Archive (`ingest-l2`, `status`, `reanalyze`)
- **Zero duplicate work:** Tracks every processed `obs_id` in a human-readable `manifest.json`. Re-running `ingest-l2` with overlapping exposure lists skips already-archived exposures before downloading a single byte; interrupted runs resume cleanly.
- **6-parameter 2D affine alignment (`Affine2D`) + multi-aperture sub-pixel photometry:** Solves detector roll, scale, shear, and dither shifts (`0.07–0.32 px` RMS) and extracts **three concentric fractional circular apertures (`r = 1.5, 2.5, 3.5 px`)**, propagated errors, local sky background, sub-pixel centroid shifts `(dx, dy)`, and raw Roman DQ bitmasks into atomic LZ4-compressed `RCE1` files (~124 KB/epoch, **`~1,670×` compression**).
- **Offline Proof Packet regeneration:** Optionally archives bilinearly-aligned `15 × 15` `float16` stamp cubes (`RCS1`, ~1.7 MB/epoch, **`~120×` compression**) so `reanalyze` can switch apertures (`r15` / `r25` / `r35`), tune variability thresholds, or run upgraded planet models completely offline in ~10 ms.
- See [docs/ARCHIVE_FORMAT.md](docs/ARCHIVE_FORMAT.md) for the complete binary specification and a Python reader snippet.

### 2. Exoplanet Transit & Microlensing Physics (`src/planet.rs`)
- **Box Least Squares (BLS)** single-event and periodic transit search with $R_p / R_\star$ and empirical Chen & Kipping (2017) approximate mass-radius scaling.
- **Paczyński point-lens microlensing** fitter ($t_0, t_E, u_0, A_{\max}, \Delta\chi^2$) with planetary caustic anomaly mass-ratio ($q = M_p / M_\star$) estimation.
- **Automated false-positive vetting:** `von Neumann η` temporal coherence, sub-pixel centroid-shift vetting (`PASS` / `CHECK_CENTROID` / `BLEND_WARNING`), multi-aperture blend ratio (`flux_r35 / flux_r15`), 4 nearby quiet comparison stars, and monopole vs. dipole difference cutouts.

### 3. Calibrated Linear ASDF Science Engine (`inspect-asdf`, `count-asdf`, `compare-catalog`, `completeness`)
- Pure-Rust ASDF YAML + binary block reader supporting raw, `zlib`, and chunked `lz4` blocks (`float32` science, `float16` `err`, `uint32` `dq`, `weight`).
- Exact ICRS `(RA, Dec)` sky coordinates for **both** L3 skycells (`fitswcs_imaging` FITS TAN projection) and L2 detector frames (full `gwcs/wcs` 5th-order distortion polynomials + DVA velocity aberration + Gaia DR3 Tweakreg `tp_affine` + 3D Euler sky rotation, verified to `< 0.1 mas` against STScI `s_region` footprints).
- Empirical `11 × 11` PSF construction + 2-pass bilinear PSF-subtraction deblending + DAOFIND star/galaxy morphology (`fwhm_px`, `sharpness`, `roundness`, `psf_chi2`, `is_extended`).
- Native STScI L4 `*_cat.parquet` cross-matching and artificial-star completeness testing.

### 4. SIMD DeepZoom JPEG Mosaic Engine (`count-tiles`, `benchmark`)
- ARM64 NEON (`vld3q_u8` / `vmaxq_u8` luminance, vectorized 3×3 peak mask), fused streaming PSF + background passes, 64-bucket MSD radix sort, and `openat` + single-`read()` JPEG EOI short-circuiting.
- Emits per-tile CSV heatmaps, luminosity histograms, color-index distributions, and `8 × 8` Color–Magnitude Diagram grids.

---

## Verified Real-Data Benchmarks

| Dataset | Scope | Result | Speed / Compression |
|---|---|---|---|
| **Roman Program `1054` L3 `F146`** (Galactic Center) | 10 skycell tiles (`250M` float32 px, `2.96 GB`) | **`1,777,012` stars** (`673,076` PSF-deblended), **`93.9%` 2-px recall** vs. STScI L4 Parquet | **`4.91 s`** pure compute (`~51M px/s`) |
| **Roman Program `1018` L2 `F146`** (LMC `wfi01`) | 13 exposures (`15.78 h`, `2.70 GB` raw) | **`0.75%` (`7.5 mmag`)** median quiet-star RMS across 4,000 stars; `1.0003–1.0064` zeropoint stability; real detached eclipsing binary (`0.04 px` centroid shift) | **`120×–1,670×`** condensed archive compression; `10 ms` offline `reanalyze` |
| **Milky Way Core DeepZoom Mosaic** | 160,782 JPEG tiles (`256 × 256`) | **`69,123,334` stars** (`balanced` preset), exact bit-for-bit parity | **`42,858 tiles/s`** kernel, **`18.69 s`** full E2E |

---

## Build

Requires Rust (stable, edition 2021+) and `libturbojpeg`:

```bash
# macOS
brew install jpeg-turbo

# Ubuntu / Debian
sudo apt-get install -y libturbojpeg0-dev

# Build optimized native binary
RUSTFLAGS="-C target-cpu=native" cargo build --release
```

---

## CLI Quick Reference

### Stream & Archive Roman L2 Time-Series Exposures
```bash
# 1. Incrementally stream L2 exposures from STScI S3 into a condensed archive
#    (already-ingested obs_ids are skipped automatically; raw .asdf files are discarded)
./target/release/roman-star-analyzer ingest-l2 \
  --archive out/lmc_wfi01 \
  --top-candidates 12 \
  https://stpubdata.s3.amazonaws.com/roman/public/1018/L2/r0101802001001001001_0001_wfi01_f146_cal.asdf \
  https://stpubdata.s3.amazonaws.com/roman/public/1018/L2/r0101802001001001050_0001_wfi01_f146_cal.asdf

# 2. Inspect exactly what has been processed (zero network, instant)
./target/release/roman-star-analyzer status --archive out/lmc_wfi01 --table

# 3. Re-run detection & planet models offline on a different aperture or threshold
./target/release/roman-star-analyzer reanalyze \
  --archive out/lmc_wfi01 \
  --aperture r15 \
  --min-chi2 3.0 \
  --top-candidates 20
```

### Count & Validate Single Roman L2/L3 ASDF Frames
```bash
# Inspect ASDF metadata, WCS, and binary blocks
./target/release/roman-star-analyzer inspect-asdf frame_coadd.asdf

# 2-pass PSF-subtraction photometry + AB magnitudes + (RA, Dec) CSV export
./target/release/roman-star-analyzer count-asdf frame_coadd.asdf \
  --k-sigma 5.0 --deblend-passes 2 --export-csv out/stars.csv

# Cross-match against official STScI L4 catalog & run completeness test
./target/release/roman-star-analyzer compare-catalog \
  --asdf frame_coadd.asdf --catalog frame_cat.parquet
./target/release/roman-star-analyzer completeness frame_coadd.asdf --k-sigma 5.0
```

### Count DeepZoom JPEG Tile Mosaics
```bash
./target/release/roman-star-analyzer count-tiles \
  --dir /path/to/tiles/milky-way-core/17 \
  --sensitivity balanced \
  --export-csv out/tiles.csv \
  --export-json out/summary.json
```

---

## Data Attribution & License

Public Roman Space Telescope commissioning and science data products are hosted by the Mikulski Archive for Space Telescopes (MAST) at STScI (`s3://stpubdata/roman/public/`).

Released under the [MIT License](LICENSE).
