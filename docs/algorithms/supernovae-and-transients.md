# Supernovae & Transients (`explosion_transient`)

> **Code modules:** [`src/transients.rs`](../../src/transients.rs) · [`src/timeseries.rs`](../../src/timeseries.rs) · [`src/confidence.rs`](../../src/confidence.rs) · [`src/share.rs`](../../src/share.rs) · [`tests/phase3_forced_multivisit_tests.rs`](../../tests/phase3_forced_multivisit_tests.rs)

---

## 1. Observer Overview

Supernovae, novae, and other eruptive transients suddenly brighten — sometimes on blank sky where no star was previously cataloged — and stay bright over many exposures.

This discovery group collects **stationary transient candidates** from difference images and **large sustained outbursts** (`≥ 0.8 mag`) on cataloged stars. The pipeline does not perform spectroscopic or light-curve supernova subclassification (Type Ia vs core-collapse).

---

## 2. Technical Detection Pipeline (`src/transients.rs`, `src/timeseries.rs`)

1. **Stationary `RCTD1` clustering (`transients.rs:2667–2796`):**
   - After moving tracks and recurring detector artifacts are removed, `RCTD1` (`≥ 6σ` scalar-scaled difference) detections are clustered within a **`0.75 px`** reference-coordinate radius, using circular vector averaging for sky RA coordinates.
   - Clusters require at least **`MIN_NEW_SOURCE_EPOCHS = 3`** distinct epochs, positional scatter `< 0.35 px`, and qualifying stamp evidence.
   - Blank-sky (`TRANSIENT_FLAG_BLANK_SKY`) and near-extended (`TRANSIENT_FLAG_NEAR_EXTENDED`) flags are recorded. In the inventory, `isNewSource` is copied from `TRANSIENT_FLAG_BLANK_SKY` (`share.rs:2634`) and is not by itself proof of an earlier non-detection.
2. **Optional forced photometry (`--forced-new-sources`, default `false` — `main.rs:308`, `transients.rs:3371–3668`):**
   - When enabled, the engine measures local advisory `r25` aperture photometry at each stationary cluster's registered centroid across archived exposures, reporting `3σ` upper limits as `3 × flux_err`.
   - Historical ASDF inputs are SHA-256 verified whenever an expected manifest digest is present; unavailable historical files emit explicit `valid: false` placeholders.
3. **Cross-visit & multiband linking (`transients.rs:4045–4305`):**
   - Matches non-extended catalog stars across visits within `0.25″` (`reference SNR ≥ 40`, positive flux) and computes a `3σ` MAD-clipped median flux ratio (`interVisitZpRatio`) and median uncertainty (`zpRatioErr = 1.4826 × MAD / √N`), requiring **`≥ 25` surviving calibration stars** (`MIN_CROSS_VISIT_CALIBRATION_STARS = 25`). If fewer than `25` stars survive clipping (or `0` stars match), `calibrated = false`, `zpRatio = null`, `zpRatioErr = null`, and `sensitivityValidated = false`; all same-filter visit pairs are explicitly emitted in `bandZeropoints` even at `0` matches. Earlier-visit sensitivity uses the 10th percentile of extrapolated `8σ` stellar flux limits as a field-level proxy.
   - Cross-filter visits (e.g., `F146` vs `F213`) cannot set `sameFilterValidated = true`.
4. **Catalog-star sustained outbursts (`timeseries.rs:5338–5364`):**
   - For cataloged stars with amplitude `≥ 0.8 mag`, median flux `> 1.8×` minimum flux, a reference anchor logarithmically closer to minimum than maximum, and `≥ 2` floor points `≤ 2×` minimum flux, `estimate_robust_baseline_flux()` anchors the baseline to the quiescent floor so sustained eruptions are not inverted into fake dips.

---

## 3. Quality-Control Checks & Catalog Status

- **Stamp & saturation screening:** Supporting `9×9` stamps are checked for dipole structure and artifacts; master-frame saturated-core circular masks reject nearby residuals.
- **External catalog matching (`share.rs:2574`):** Stationary transients optionally check a local Transient Name Server (TNS) CSV cache within `2.5″`. They do **not** automatically query Gaia DR3 or AAVSO VSX per stationary detection, and the current inventory entry in `gbtds_f3_wfi16` (`4` detections, peak SNR `6.9`, `MEDIUM`) carries `UNVERIFIED_CATALOG_SKIPPED`.

---

## 4. Authoritative Confidence Policy (`src/confidence.rs:417–444, 605–677`)

- **Stationary new-source `HIGH`:** Requires **`≥ 6` detections**, **`≥ 3` distinct detector placements** (dithers), valid WCS, position scatter `≤ 0.20 px`, peak SNR `≥ 10`, `≥ 2` clean stamps, and reference flux `≤ 1.5`.
- **Stationary new-source `MEDIUM`:** Requires **`≥ 4` detections**, **`≥ 1` clean stamp**, valid WCS, position scatter `< 0.35 px`, and peak SNR `≥ 6` (without meeting all `HIGH` cuts).
- **Stationary new-source `LOW`:** Requires **`≥ 1` clean stamp** and either `3` detections, OR `≥ 4` detections failing one or more `MEDIUM` cuts (for example, missing WCS, scatter `≥ 0.35 px`, or peak SNR `< 6`). **`0` clean stamps** returns `INSUFFICIENT` with `MISSING_MORPHOLOGY` (evaluated first), and fewer than `3` detections with clean stamps returns `INSUFFICIENT` with `INSUFFICIENT_CLEAN_EPOCHS`.
- **Catalog-star outburst `HIGH`:** Requires `≥ 16` clean epochs, `≥ 2` genuinely brightened clean epochs (single-epoch spikes are hard-vetoed as `SINGLE_EPOCH_OUTLIER`), no hard vetoes, `multi_channel_ok`, amplitude `≥ 0.8 mag`, no accepted periodic or flare fit, and no ambiguity flag.

---

## 5. Literature References

1. **Roman supernova survey design:** Hounsell, R., Scolnic, D., Foley, R. J., et al. (2018), *Simulations of the WFIRST Supernova Survey and Forecasts of Cosmological Constraints*, *ApJ*, 867, 23 — [DOI:10.3847/1538-4357/aac08b](https://doi.org/10.3847/1538-4357/aac08b).
2. **Proper image subtraction:** Zackay, B., Ofek, E. O., & Gal-Yam, A. (2016), *Proper Image Subtraction—Optimal Transient Detection, Photometry, and Hypothesis Testing*, *ApJ*, 830, 27 — [DOI:10.3847/0004-637X/830/1/27](https://doi.org/10.3847/0004-637X/830/1/27).
3. **Optimal image subtraction:** Alard, C., & Lupton, R. H. (1998), *A Method for Optimal Image Subtraction*, *ApJ*, 503, 325 — [DOI:10.1086/305984](https://doi.org/10.1086/305984).
