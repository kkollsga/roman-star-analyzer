# Roman Star Analyzer

[![CI](https://github.com/kkollsga/roman-star-analyzer/actions/workflows/ci.yml/badge.svg)](https://github.com/kkollsga/roman-star-analyzer/actions/workflows/ci.yml)
[![Verify Contributions](https://github.com/kkollsga/roman-star-analyzer/actions/workflows/verify-contribution.yml/badge.svg)](https://github.com/kkollsga/roman-star-analyzer/actions/workflows/verify-contribution.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

**Explore the Milky Way and hunt for real exoplanets in public NASA Nancy Grace Roman Space Telescope data — right from your laptop.**

`roman-star-analyzer` is a fast, scientifically vetted Rust + WebGL2 toolkit built for **citizen scientists, astronomy hobbyists, and researchers** who want to get in on the action with NASA's Roman Space Telescope public archive (`s3://stpubdata/roman/public/`).

- **Zero-clutter Interactive Milky Way Explorer:** Watch tens of millions of stars bloom across the sky in 60 FPS WebGL2, explore 100 famous Milky Way stars, switch to **Planet Discovery Mode**, and run real multi-epoch Roman planet scans tile by tile.
- **Real NASA Science (No Simulated Planets):** Streams real 207–330 MB Roman L2 `.asdf` exposures directly from STScI S3, compresses them `120×–450×` into calibrated `RCE3` shards (`MJy/sr`, `r15/r25/r35` apertures + 2D PSF + Lanczos-3 DIA), discards raw files immediately, and cross-matches signals live against **ESA Gaia DR3** (with proper-motion propagation), **AAVSO VSX**, **2MASS IR**, and the **NASA Exoplanet Archive**.
- **Safe Opt-In Progress Sharing & Auto-Updating Inventory:** Optionally share your scanned sectors via Pull Request — verified automatically against NASA's real STScI S3 files by zero-trust GitHub Actions CI — while your local app automatically stays in sync as the community scans new sectors!

---

## Quick Start for Hobbyists (5 Minutes)

### 1. Prerequisites
Install **Rust** (`rustup.rs`), **Node.js 18+**, and `libturbojpeg`:

```bash
# macOS
brew install jpeg-turbo node

# Ubuntu / Debian
sudo apt-get install -y libturbojpeg0-dev nodejs
```

### 2. Clone & Build
```bash
git clone https://github.com/kkollsga/roman-star-analyzer.git
cd roman-star-analyzer
RUSTFLAGS="-C target-cpu=native" cargo build --release
```

### 3. Launch the Interactive Milky Way & Planet Explorer
No `npm install` required — pure zero-dependency Node.js + WebGL2:

```bash
# Launch immediately with pre-saved Milky Way star scan & local Roman planet sectors
node web/server.mjs --presaved

# Or start fresh in low-saturation mode
node web/server.mjs --fresh
```
Open **[http://127.0.0.1:4173](http://127.0.0.1:4173)** in your browser!

### What You Can Do Inside the App
1. **★ Star Count Mode:** Pan and zoom across the Milky Way (`+`/`-`, `0` reset, `F` fullscreen), click processed tiles for star-count & color breakdowns, and open **100 Famous Milky Way Stars** to fly to Antares, Sirius, S2, and more.
2. **✦ Planet Discovery Mode:** Toggle **Planet Discovery** at top-center to dim unscanned sectors and highlight Roman multi-epoch fields.
   - Click a surveyed tile (or choose **Scan Random Unscanned Tiles** for `1`, `5`, `15`, or `25` tiles with real measured ETA) to run native Rust photometry and inspect every detected variable star or planet candidate with looping isolated star timelines, real F146 light curves (`±1σ` error bars + quiet comparison stars), and centroid vetting.
   - Click **Check NASA S3 for New Exposures** anytime to incrementally fetch only brand-new Roman observations as NASA releases more cadence.
   - Open the **Discovery Ledger** to track every confirmed re-detection, candidate, and known variable system — including what your machine found and when.
3. **Automatic Community Inventory Sync:** When the app starts (and every 15 minutes in the background, or via **Milky Way Menu → Sync Community Inventory**), it checks GitHub's [`inventory/community_inventory.json`](inventory/community_inventory.json) using lightweight HTTP `ETag` caching (`0` wasted bandwidth when unchanged) and automatically lights up newly verified community sectors on your map!

---

## Get in on the Action: Citizen-Science Contributor Guide

Want to help scan new Roman Space Telescope sectors and share verified progress safely with the community?

### How We Prevent Fake Data & Security Issues (Zero-Trust Verification)
Because all raw Roman `.asdf` exposures live on NASA/STScI's public, immutable S3 bucket (`https://stpubdata.s3.amazonaws.com/roman/public/`), **nobody can fake a planet discovery**:
1. **Strict Origin Allowlist:** Contribution shards ONLY accept official `https://stpubdata.s3.amazonaws.com/roman/public/...asdf` URLs (local files, custom URLs, and symlinks are hard-rejected).
2. **Privacy by Default:** `export-shard` strips all local file paths, hostnames, usernames, and raw `.asdf` files. Only your chosen public handle (`1–24` letters/digits/`_`/`-`) and compressed observables are exported.
3. **Trusted Sandboxed CI (`verify-contribution.yml`):** Pull Requests touching `contributions/` NEVER execute contributor code — GitHub Actions builds our pinned `main`-branch Rust binary and runs `verify-contribution` on the data files only.
4. **Deterministic NASA S3 Replay:** CI checks `profile_digest` (`roman-l2-v3-mjy-rce3`), SHA-256 digests, and size caps (`≤ 25 MiB` total / `≤ 5 MiB` per file), then downloads real exposures from NASA STScI S3 and replays the extraction. **If any shard claims a planet candidate or confirmed exoplanet, CI automatically forces 100% full-epoch NASA S3 replay** and independent offline reanalysis before passing!

### Step-by-Step: Scan & Share a Roman Sector

```bash
# 1. Sync the latest community inventory so you don't duplicate an already-scanned sector
./target/release/roman-star-analyzer sync-inventory

# 2. Stream a new Roman L2 sector (e.g., WFI03 in Galactic Bulge program 1054) into a calibrated RCE3 archive
./target/release/roman-star-analyzer ingest-l2 \
  --archive out/v3_sectors/gbtds_f1_wfi03 \
  --max-stars 10000 \
  --aperture r25 \
  https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/r0105402002001002001_0001_wfi03_f146_cal.asdf \
  https://stpubdata.s3.amazonaws.com/roman/public/1054/L2/r0105402002001002001_0003_wfi03_f146_cal.asdf \
  ... # add more exposures for that chip

# 3. Cross-match top candidates against Gaia DR3 (with proper motion), 2MASS, VSX, & NASA Exoplanet Archive
./target/release/roman-star-analyzer crossmatch --archive out/v3_sectors/gbtds_f1_wfi03 --table

# 4. Export a sanitized, privacy-stripped Contribution Shard (opt-in!)
./target/release/roman-star-analyzer export-shard \
  --archive out/v3_sectors/gbtds_f1_wfi03 \
  --out contributions/gbtds_f1_wfi03/your_handle \
  --contributor your_handle \
  --region-id milky-way-heart \
  --tile-gx 10 --tile-gy 17

# 5. (Optional) Verify your batched PR locally before pushing (min 5 sectors or 10% of open sectors, >= 6 epochs/sector)
./target/release/roman-star-analyzer verify-batch \
  --shards contributions/gbtds_f1_wfi03/your_handle \
  --shards contributions/gbtds_f1_wfi04/your_handle \
  --shards contributions/gbtds_f1_wfi05/your_handle \
  --shards contributions/gbtds_f1_wfi06/your_handle \
  --shards contributions/gbtds_f1_wfi07/your_handle \
  --replay 1
```

Then open **one batched Pull Request** with your `contributions/<sector>/<handle>/` folders!
- **Minimum batch policy:** To avoid 1-tile PR churn on GitHub, PRs must include at least **`5` distinct sectors** (or **`≥ 10%`** of remaining open sectors near the end of a survey, whichever is smaller) and **`≥ 6` aligned exposures** per sector.
- **Zero-trust CI & trusted receipt minting:** PRs cannot submit `verification.json` or modify `inventory/community_inventory.json`. GitHub Actions runs the pinned verifier from `main` against NASA STScI S3 (`100%` bit-exact full replay on any planet claim); once merged, trusted post-merge CI (`.github/workflows/mint-inventory.yml`) mints snapshot-bound `verification.json` receipts and updates [`inventory/community_inventory.json`](inventory/community_inventory.json).
- **Zero-redownload algorithm upgrades:** Whenever detection/vetting algorithms advance (`DETECTION_ALGORITHM_VERSION`), trusted CI automatically runs `reanalyze-inventory` completely offline across all verified `RCE3` shards (~22 ms/sector, **0 bytes downloaded from NASA**).
- **Automatic storage cleanup:** Every downloaded `~207 MB` raw `.asdf` frame is protected by RAII `Drop` guards and immediately deleted the instant its epoch is extracted into `RCE3` (bounding peak temp disk usage to 1 frame). You can also sweep any interrupted runs with `cleanup --roots out/`.

*(You can also trigger both **Sync Community Inventory** and **Share Scanned Sector** directly from the **Milky Way** menu inside the web app!)*

---

## Scientific Integrity & Verified Benchmarks

We hold our pipeline to strict research honesty:
- **No fabricated planets:** Unvetted single-lens brightenings, isolated spikes, eclipsing binaries, correlated chip-wide systematics (`EPOCH_SYSTEMATIC`), diluted blended binaries (`BLENDED_BINARY`), and known Gaia/VSX variables are never promoted to planet candidates. Positional proximity (`≤ 3"`) to a NASA Exoplanet Archive host is labeled `KNOWN_PLANET_HOST_NEARBY`, never a confirmed recovery.
- **Exact `0.00%` null test:** Six copies of a real 259 MB Roman WFI01 F146 calibrated exposure produce `0.00%` RMS, `0` false variables, and `1.0000` zeropoint across all five modes (`r15`, `r25`, `r35`, `psf`, `dia`).
- **Sub-milliarcsecond WCS (`< 0.01 mas`):** Full L2 `gwcs` 5th-order distortion + DVA + Tweakreg `tp_affine` and L3 FITS TAN match official STScI ASDF footprints to `< 0.01 mas`.
- **Calibrated `RCE3` profile versioning (`roman-l2-v4-mjy-rce3`):** Locks canonical `10,000`-star per-chip extraction + 4-basis Alard-Lupton/Bramich matched-kernel DIA so independent contributors produce bit-identical `catalog_digest`s and deterministic STScI S3 replay (`verify --replay`).

| Dataset | Scope | Measured Result | Speed / Compression |
|---|---|---|---|
| **Roman Program `1054` L2 `F146` (`gbtds_f1_wfi01`)** | 16 epochs, `10,000` stars (`3.50 GB` raw) | **`1.22%`** quiet `r25` RMS (`0.94%` Lanczos-3 DIA), `9` known OGLE/VSX systems re-detected, `0` false planet claims | **`~450×`** compressed `RCE3` archive; `50 ms` offline `reanalyze` |
| **Roman Program `1018` L2 `F146` (`lmc_1018_wfi01_21h`)** | 20 epochs, `8,000` stars (`4.15 GB` raw) | **`0.74%`** (`7.4 mmag`) quiet `r25` RMS, `12/12` Gaia DR3 proper motions matched | `60 ms` offline `reanalyze` |
| **Roman Program `1054` Full L3 `F146` Mosaic** | `193 / 193` skycells (`57.76 GB` raw) | **`37,032,590` stars**, `90–95%` recall vs. STScI L4 Parquet | **`125.5 s`** Rust compute (`62.5×` smaller `RCC1`) |
| **Milky Way DeepZoom Mosaic** | `160,782` tiles (`256 × 256`) | **`69,123,334` stars** (`balanced`), bit-exact parity | **`42,858 tiles/s`** kernel, **`18.69 s`** E2E |

---

## CLI Command Reference

### Time-Series Archiving, Planet Hunting & Lookup
| Command | Purpose |
|---|---|
| `ingest-l2` | Stream Roman L2 `.asdf` exposures from STScI S3 into a calibrated `RCE3` archive |
| `ingest-field` | Multi-detector ingestion grouped across all 18 Roman WFI chips (`wfi01`..`wfi18`) |
| `reanalyze` | Offline differential zeropointing, BLS transit search, Paczyński microlensing, & Proof Packets (`--aperture r25\|r15\|r35\|psf\|dia`) |
| `crossmatch` | Batch cross-match candidates against ESA Gaia DR3 (with proper motion), 2MASS, AAVSO VSX, & NASA Exoplanet Archive |
| `lookup` | Instant lookup by Gaia DR3 ID, OGLE/VSX name, `RSA J...`, `2MASS J...`, `(RA, Dec)`, or `#star_id` with optional `--html` interactive dossier |
| `db-pack` | Compact into `< 1 ms` seekable `catalog.rcc1` + `timeseries.rcts1` + separate `RCI1` tiled native image DB |
| `validate` / `verify` | Structural SHA-256 verification and live STScI S3 deterministic replay (`--replay <k>`) |
| `merge` | Commutative, idempotent merge of verified shards with conflict quarantine |
| `status` | Human-readable or JSON archive inventory & digest report |

### Community Progress Sharing & Inventory Sync
| Command | Purpose |
|---|---|
| `sync-inventory` | Fetch latest `inventory/community_inventory.json` from GitHub via ETag conditional GET |
| `export-shard` | Export a sanitized, privacy-stripped Contribution Shard for PR submission |
| `verify-contribution` | Zero-trust single-shard verifier (origin allowlist, size caps, profile check, STScI S3 replay; 100% replay on planet claims) |
| `verify-batch` | Batched PR gate enforcing minimum sectors / open-sector fraction, minimum epochs/sector, untrusted receipt rejection, & S3 replay |
| `reanalyze-inventory` | Re-run offline planet/variability detection across all verified `RCE3` shards (`0` NASA bytes downloaded) and update `detectionVersion` |
| `cleanup` | Sweep orphaned `_stream_tmp_*` / `tmp_ingest_*` / `tmp_verify_*` download staging remnants |
| `build-inventory` | Rebuild `inventory/community_inventory.json` from verified sector directories |

### Single-Frame ASDF & DeepZoom Mosaic Tools
| Command | Purpose |
|---|---|
| `inspect-asdf` / `count-asdf` | Inspect Roman `.asdf` headers/WCS or run 2-pass PSF-subtraction photometry with `(RA, Dec)` & AB mags |
| `compare-catalog` / `completeness` | Benchmark against official STScI L4 `*_cat.parquet` catalogs & run artificial-star recovery |
| `count-tiles` / `scan-grid` / `benchmark` | High-speed SIMD DeepZoom JPEG mosaic star counting |

See [docs/ARCHIVE_FORMAT.md](docs/ARCHIVE_FORMAT.md) for the binary specification (`RCE2`/`RCE3`, `RCC1`, `RCTS1`, `RCI1`).

---

## Running the Test Suite

```bash
cargo test --locked
```

---

## Data Attribution & License

Public Nancy Grace Roman Space Telescope commissioning and science data products are hosted by the Mikulski Archive for Space Telescopes (MAST) at STScI (`s3://stpubdata/roman/public/`).

Released under the [MIT License](LICENSE).
