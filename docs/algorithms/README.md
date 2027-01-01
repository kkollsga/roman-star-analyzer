# Roman Star Analyzer — Algorithm & Methodology Guide

This guide explains how **Roman Star Analyzer** finds, checks, and classifies astronomical signals in public NASA Nancy Grace Roman Space Telescope data.

We write this documentation for two readers at the same time:
- **Curious observers and citizen scientists** who want to understand how each discovery works in plain language.
- **Professional astronomers and reviewers** who want to audit our exact detection rules, false-positive vetoes, source modules, and peer-reviewed references.

> **Writing Standard:** These pages follow **ASD-STE100 (Simplified Technical English)** to roughly **85%**: short active sentences, consistent terms, and clear structure, while keeping standard astrophysical and statistical terminology (defined on first use).

---

## Discovery Types (Per-Class Methodology Pages)

| # | Discovery Type | What It Measures | Guide |
|---|---|---|---|
| 1 | **Planets & Microlensing** | Periodic transit dips (BLS) and gravitational microlensing brightenings (Paczyński / FSPL) | [planets-and-lenses.md](planets-and-lenses.md) |
| 2 | **Asteroids & Solar System Movers** | Moving point sources linked across difference images (`RCTD1`) and across detector chips | [asteroids-and-movers.md](asteroids-and-movers.md) |
| 3 | **Supernovae & Transients** | Stationary new-source outbursts, forced photometry, and cross-visit brightening | [supernovae-and-transients.md](supernovae-and-transients.md) |
| 4 | **Stellar Flares** | Rapid fast-rise, exponential-decay (FRED) brightenings on existing stars | [stellar-flares.md](stellar-flares.md) |
| 5 | **Eclipsing Binaries** | Symmetric and partial-edge stellar eclipses under uneven Roman cadence (`det-v9`) | [eclipsing-binaries.md](eclipsing-binaries.md) |
| 6 | **Pulsating & Rotating Variables** | Periodic and quasi-periodic brightness cycles across multiple apertures | [variable-stars.md](variable-stars.md) |
| 7 | **Unexplained Signals** | Real, vetted anomalies that do not match a standard physical template yet | [unexplained-signals.md](unexplained-signals.md) |

---

## Shared Pipeline Architecture (Zero-Rescan Design)

The pipeline separates **immutable raw extraction** from **re-runnable scientific classification**. This split lets us upgrade detection algorithms across all 126 sectors in seconds without re-downloading terabytes from NASA STScI S3.

### Stage 1 — Calibration and Extraction (`roman-l2-v5` / `ROMAN-SNAPSHOT-V4`)
1. **Stream and delete:** The Rust engine downloads one Roman Level-2 `.asdf` exposure (`~210–330 MB`) at a time, extracts calibrated measurements, and deletes the raw file immediately via RAII guards.
2. **Coordinate registration:** Each exposure aligns to the sector master frame (`±64 px` coarse shift plus sub-pixel affine transform) and reads the exact Generalized World Coordinate System (GWCS) solution.
3. **Multi-channel photometry (`RCE3`):** For up to 10,000 catalog stars per detector, the engine records three concentric circular apertures (`r15 = 1.5 px`, `r25 = 2.5 px`, `r35 = 3.5 px`), 2D empirical Point-Spread Function (PSF) photometry, Difference-Image Analysis (DIA) flux, Data Quality (DQ) flags, and local sky RMS in physical `MJy/sr` units.
4. **Difference-image transients (`RCTD1`):** The engine builds a 4-basis Alard–Lupton / Bramich convolution kernel against the median reference frame and stores every `≥ 5σ` residual peak, its `9×9` pixel stamp, shape moments, and dipole score.
5. **Postage stamps (`candidate_stamps.json`):** The engine retains real `15×15` pixel cutouts (`1.65″ × 1.65″` at Roman's `0.11″/px` scale) for top candidates (`CANDIDATE_STAMP_BUFFER = 36` on ingest, plus parallel `backfill-stamps` for complete ledger coverage).
6. **Provenance metadata (`roman-l2-v5`):** Each epoch stores exact spacecraft ephemeris position/velocity (`ICRS`), exposure time, saturated-core geometry, and IEEE-754 bit-exact SHA-256 snapshot digests (`src/archive.rs`, `src/io/asdf.rs`).

### Stage 2 — Baseline Estimation and Vetting (`det-v9-visit-baseline-eb-morphology`)
- **Clock-time Voronoi visit-weighted baseline:** Roman surveys often group exposures into uneven visits (for example, 5 exposures per visit early and 2 exposures per visit later). An unweighted median locks onto the densest visits and creates false drops or false outbursts. `estimate_robust_baseline_flux()` (`src/timeseries.rs`) groups epochs by timestamp gaps (`VISIT_GAP_HOURS = 0.15 h`) and weights each visit by its trapezoidal/Voronoi clock-time interval.
- **Zero-trust verification:** Every community contribution PR undergoes automated replay against the live NASA STScI S3 archive (`verify-contribution.yml`) before GitHub Actions mints trusted receipts and updates `inventory/community_inventory.json`.

---

## Confidence Tiers (Strict Scientific Honesty)

Every published candidate receives one of three visible tiers (vetoed and insufficient records are excluded from public discovery counts):

| Tier | Meaning | Standard Requirements |
|---|---|---|
| **`HIGH`** | Strong, clean astrophysical signal | `≥ 16` DQ-clean epochs (or `≥ 5` epochs for moving objects), passes all systematic/blend/PSF vetoes, and has complete event morphology. |
| **`MEDIUM`** | Real signal that needs follow-up or longer baseline | Passes vetting, but shows partial edge coverage (`PARTIAL_ECLIPSE_EDGE`), a single non-repeating transit/lens event in a short 5-day baseline, or an unsolved asteroid orbit (`Unassessed · Needs Orbit`). |
| **`LOW`** | Sparse-coverage watchlist | Valid detection in `< 16` clean epochs (`SPARSE_COVERAGE`), held honestly until additional exposures deepen the sector. |

---

## Core Pipeline References

- **Roman Space Telescope & Wide Field Instrument:** Spergel, D., Gehrels, N., Baltay, C., et al. (2015), *Wide-Field InfraRed Survey Telescope—Astrophysics Focused Telescope Assets (WFIRST-AFTA) 2015 Report*, [arXiv:1503.03757](https://arxiv.org/abs/1503.03757).
- **Crowded-field PSF and aperture photometry:** Stetson, P. B. (1987), *DAOPHOT: A computer program for crowded-field stellar photometry*, *PASP*, 99, 191 — [DOI:10.1086/131977](https://doi.org/10.1086/131977).
- **Optimal image subtraction (DIA):** Alard, C., & Lupton, R. H. (1998), *A Method for Optimal Image Subtraction*, *ApJ*, 503, 325 — [DOI:10.1086/305984](https://doi.org/10.1086/305984); Zackay, B., Ofek, E. O., & Gal-Yam, A. (2016), *Proper Image Subtraction—Optimal Transient Detection, Photometry, and Hypothesis Testing*, *ApJ*, 830, 27 — [DOI:10.3847/0004-637X/830/1/27](https://doi.org/10.3847/0004-637X/830/1/27).
- **Astrometric reference catalog:** Gaia Collaboration, Vallenari, A., et al. (2023), *Gaia Data Release 3: Summary of the content and survey properties*, *A&A*, 674, A1 — [DOI:10.1051/0004-6361/202243940](https://doi.org/10.1051/0004-6361/202243940).
