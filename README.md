# Roman Star Analyzer

[![CI](https://github.com/kkollsga/roman-star-analyzer/actions/workflows/ci.yml/badge.svg)](https://github.com/kkollsga/roman-star-analyzer/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

High-performance star counting, empirical PSF-subtraction photometry, **idempotent condensed L2 time-series archiving**, and exoplanet transit / gravitational microlensing analysis in Rust for the **Nancy Grace Roman Space Telescope**.

Designed to stream raw ~207–330 MB Roman L2/L3 `.asdf` science frames directly from STScI's public AWS S3 archive (`s3://stpubdata/roman/public/`), extract rich multi-aperture observables and aligned postage-stamp cutouts, discard raw frames immediately, and support **millisecond offline re-analysis** whenever detection or planet-fitting algorithms evolve.

---

## Key Capabilities

### 1. Verifiable Condensed L2 Archive (`v2`: `catalog-build`, `catalog-pack`, `db-pack`, `ingest-l2`, `validate`, `verify`, `merge`, `status`, `reanalyze`, `crossmatch`, `lookup`)
- **Two-Tier Lookup-Optimized Database (`RCC1` + `RCTS1` + separate `RCI1` Image Store):**
  - `catalog.rcc1`: Morton Z-order spatial blocks (`4,096` stars/block) with 52 byte-transposed SoA planes + LZ4 + SHA-256 (`~38 B/star`, `8×` smaller than JSON, `< 1 ms` cone search).
  - `timeseries.rcts1`: Star-major **delta-vs-base** LZ4 time-series DB (`0.01%` / `0.1 mmag` fixed-point deltas + exact `f32` escape table for `> ±327%` microlensing excursions; `~5–9 B/star-epoch`, **`< 1 ms` O(1) single-star seek** across hundreds/thousands of epochs).
  - `roman_images/<obs_id>.rci1`: Separate `256×256` tiled `float16` LZ4 high-res native `0.11"/px` Roman image database (`~10×` smaller than raw `.asdf`, **`< 3 ms` random-access cutout** rendering **Original High-Res | Extracted Star Model | Residual** side by side).
  - Compact any archive with `roman-star-analyzer db-pack --archive <dir> --with-image`.
- **Zero-trust volunteer load sharing:** Publish one canonical SHA-256-fingerprinted `catalog.json` per `(field, detector, filter)` via `catalog-build`. Independent contributors process disjoint epoch slices (`ingest-l2 --catalog <canonical.json> --no-analyze`), producing `56 B/star` LZ4 `RCE2` shards (~295 KB/epoch per 10k stars) bound to `catalog_digest`, `profile_digest`, STScI S3 `ETag` / `x-amz-version-id`, `input_sha256`, and `payload_sha256`.
- **Cryptographic validation & independent S3 replay:** `validate` enforces strict path-traversal and decompression-bomb bounds before allocating; `verify --replay <k>` re-downloads `k` post-commitment challenge exposures from STScI S3 and checks exact payload parity and scientific tolerance bounds.
- **Deterministic merge with conflict quarantine:** `merge --into <dataset> <shard_a> <shard_b>` is commutative, associative, and idempotent — deduplicating identical epochs, rejecting catalog/profile mismatches, and quarantining payload conflicts into `conflicts/` without ever silently overwriting accepted data.
- **Calibrated L2 physics + offline reanalysis:** Converts L2 `DN/s` into physical `MJy/sr` via STScI `photometry.conversion_megajanskys` and `pixel_area`, enforces unique one-to-one iteratively clipped `Affine2D` alignment quality gates, stores **three concentric sub-pixel apertures (`r = 1.5, 2.5, 3.5 px`) with per-aperture uncertainties and per-aperture DQ bitmasks**, and runs offline `reanalyze` in ~90 ms (10,000 stars × 20 epochs).
- **Built-in Gaia DR3, 2MASS IR & AAVSO VSX Candidate Registry (`crossmatch`) + Instant Object Lookup (`lookup`):** Cross-matches top Proof Packet candidates against ESA Gaia DR3 TAP (with Harvard VizieR `I/355/gaiadr3` failover), 2MASS IR (`II/246/out` for dust-obscured optical dropouts), and AAVSO VSX (`B/vsx/vsx`); assigns standardized IAU-style coordinate IDs (`RSA JHHMMSS.SS±DDMMSS.S`); computes Galactic `(l, b)` and 3D Heliocentric/Galactocentric `(X, Y, Z)` coordinates when Gaia parallax/GSP-Phot distance is available; and lets contributors look up **any official ID, candidate ID, or `(RA, Dec)`** in milliseconds across all local sector archives to extract multi-aperture light curves and a standalone interactive HTML dossier.
- See [docs/ARCHIVE_FORMAT.md](docs/ARCHIVE_FORMAT.md) for the complete `RCE2` v2 binary specification and Python reader.

### 2. Exoplanet Transit & Microlensing Physics (`src/planet.rs`)
- **Strictly masked weighted two-level BLS** single-event (`O(m)` sliding window) and phase-binned periodic transit search with independent in/out-of-transit flux estimation, odd/even depth consistency, and all-star screening so shallow periodic transits are never discarded by high-variance preselection.
- **Blended Paczyński point-lens microlensing** fitter (`F(t) = F_s A(t; t_0, u_0, t_E) + F_b`) with continuous coordinate-descent refinement and localized contiguous residual gating (eliminating false planetary anomalies from model mismatch).
- **Automated false-positive vetting:** strict `dq_clean` masking across every stage, `von Neumann η` coherence, sub-pixel centroid-shift vetting (`PASS` / `CHECK_CENTROID` / `BLEND_WARNING`), multi-aperture blend ratio (`flux_r35 / flux_r15`), and 4 nearby quiet comparison stars.

### 3. Calibrated Linear ASDF Science Engine (`inspect-asdf`, `count-asdf`, `compare-catalog`, `completeness`)
- Pure-Rust ASDF YAML + binary block reader supporting raw, `zlib`, and chunked `lz4` blocks (`float32` science, `float16` `err`, `uint32` `dq`, `weight`).
- Exact ICRS `(RA, Dec)` sky coordinates for **both** L3 skycells (`fitswcs_imaging` FITS TAN projection) and L2 detector frames (full `gwcs/wcs` 5th-order distortion polynomials + DVA velocity aberration + Gaia DR3 Tweakreg `tp_affine` + 3D Euler sky rotation, verified to `< 0.1 mas` against STScI `s_region` footprints).
- Empirical `11 × 11` PSF construction + 2-pass bilinear PSF-subtraction deblending + DAOFIND star/galaxy morphology (`fwhm_px`, `sharpness`, `roundness`, `psf_chi2`, `is_extended`).
- Native STScI L4 `*_cat.parquet` cross-matching and artificial-star completeness testing.

### 4. SIMD DeepZoom JPEG Mosaic Engine (`count-tiles`, `benchmark`)
- ARM64 NEON (`vld3q_u8` / `vmaxq_u8` luminance, vectorized 3×3 peak mask), fused streaming PSF + background passes, 64-bucket MSD radix sort, and `openat` + single-`read()` JPEG EOI short-circuiting.
- Emits per-tile CSV heatmaps, luminosity histograms, color-index distributions, and `8 × 8` Color–Magnitude Diagram grids.

### 5. Interactive Milky Way Explorer (`web/server.mjs`)
- **Zero-dependency, 60 FPS WebGL2 experience** designed for beginners and hobbyists: starts full-screen on a serene low-saturation Milky Way panorama and blooms vivid color tile-by-tile as native Rust (`scan-grid --stream`) runs out-of-process at full speed.
- **Strict single-tile brightest-star bursts:** briefly highlights the largest detected stars in only one newly completed tile at a time before moving on.
- **100 Famous Milky Way Stars:** progressive zoom-disclosed starlight markers with searchable plain-English story cards and silky camera fly-to navigation.
- **Click any processed tile** for a friendly closeup card (actual `256 × 256` tile photograph, star count, stellar color balance, brightest stars, and nearby famous stars).
- **Fullscreen immersion (`F`)** with auto-hiding chrome, **pre-saved instant launch (`--presaved`)**, cinematic replay (`R`), and an integrated **Planet Hunter** sheet that runs real native Roman planet searches once the star library is loaded.

```bash
# Launch immediately with the pre-saved 69.1M-star Milky Way scan loaded (zero npm install!)
node web/server.mjs --presaved

# Or start fresh in low-saturation mode to run a live scan from scratch
node web/server.mjs --fresh
```

---

## Verified Real-Data Benchmarks

| Dataset | Scope | Result | Speed / Compression |
|---|---|---|---|
| **Roman Program `1054` Full L3 `F146` Mosaic** (Galactic Bulge) | All `193 / 193` skycells (`57.76 GB` raw) | **`37,032,590` stars** (`13.94M` PSF-deblended, `28.87M` point sources); `90–95%` recall vs. STScI L4 Parquet with `45.3 mas` astrometry | **`125.5 s`** Rust compute (`62.5×` smaller `RCC1` at `24.94 B/star`) |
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

### Distributed Citizen-Science L2 Workflow (`v2`)
```bash
# 1. Publish one canonical master catalog per (field, detector, filter)
./target/release/roman-star-analyzer catalog-build \
  https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/r0105402002001002001_0001_wfi01_f146_cal.asdf \
  --out catalog_1054_f1_wfi01.json --max-stars 10000

# 2. Contributors process disjoint epoch slices against the canonical catalog
./target/release/roman-star-analyzer ingest-l2 \
  --archive shard_a --catalog catalog_1054_f1_wfi01.json --no-analyze <EPOCHS_1_TO_32...>
./target/release/roman-star-analyzer ingest-l2 \
  --archive shard_b --catalog catalog_1054_f1_wfi01.json --no-analyze <EPOCHS_33_TO_64...>

# 3. Authenticate a contributed shard (structural checks + live STScI S3 replay)
./target/release/roman-star-analyzer validate --archive shard_a
./target/release/roman-star-analyzer verify --archive shard_a --replay 2

# 4. Deterministically merge verified shards, run offline planet analysis, & build the Gaia DR3 / 2MASS / VSX candidate registry
./target/release/roman-star-analyzer merge --into dataset_f1_wfi01 shard_a shard_b
./target/release/roman-star-analyzer status --archive dataset_f1_wfi01 --table
./target/release/roman-star-analyzer reanalyze --archive dataset_f1_wfi01 --aperture r25 --top-candidates 20
./target/release/roman-star-analyzer crossmatch --archive dataset_f1_wfi01 --limit 25 --table --export-csv dataset_f1_wfi01/analysis/candidate_registry.csv

# 5. Instantly look up any Gaia DR3 ID, OGLE/VSX name, RSA J... candidate ID, or RA/Dec and render an interactive HTML dossier
./target/release/roman-star-analyzer lookup --archives out/v3_sectors "Gaia DR3 4657986835433208192" --html out/dossier_4070.html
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
