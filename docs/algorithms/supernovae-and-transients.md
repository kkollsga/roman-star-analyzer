# Supernovae & Transients (`explosion_transient`)

> **Code modules:** [`src/transients.rs`](../../src/transients.rs) · [`src/timeseries.rs`](../../src/timeseries.rs) · [`tests/phase3_science_tests.rs`](../../tests/phase3_science_tests.rs)

---

## 1. Plain-Language Overview

Supernovae, classical novae, and tidal disruption events are cosmic explosions where a faint or previously invisible source suddenly lights up and stays bright for days, weeks, or months.

Because these explosions often appear on blank sky or inside a faint background galaxy — with no star in the initial catalog — they require difference-image detection rather than standard star-catalog photometry.

---

## 2. How the Algorithm Detects Transients

1. **Stationary clustering in `RCTD1`:** After moving objects and detector artifacts are filtered out, the engine clusters stationary residual detections at fixed sky coordinates (using circular vector averaging to avoid RA `0°/360°` wrap bugs).
2. **Minimum recurrence gate:** A stationary new-source transient must appear in at least **`MIN_NEW_SOURCE_EPOCHS = 3`** distinct accepted epochs (`src/transients.rs`), ruling out single-frame cosmic rays.
3. **Host context tagging:** Each detection records whether it falls on blank sky (`TRANSIENT_FLAG_BLANK_SKY`) or near an extended host source (`TRANSIENT_FLAG_NEAR_EXTENDED`).
4. **Pre-explosion forced photometry (`Phase 3A`):** When enabled (`--forced-photometry`), the engine measures `r25` aperture flux at the transient's exact sky position across *all* historical epochs — including pre-explosion frames where the object was not yet visible — producing complete upper-limit + rise light curves.
5. **Multi-visit & multiband linking (`Phase 3C`):** Across separate visits and Roman filters (such as `F146` and `F213`), the linker calibrates inter-visit flux zeropoints from ≥ 25 matched high-SNR steady stars (`SNR ≥ 40`) before validating whether a source was genuinely absent earlier (`sensitivityValidated`, `sameFilterValidated`). If calibration stars are unavailable, the zeropoint ratio is explicitly reported as `null` rather than assumed to be `1.0`.
6. **Sustained stellar outbursts (`P1.2`):** For cataloged stars that jump by `> 2×` and stay bright across the majority of visits (like a nova), `estimate_robust_baseline_flux()` applies a matched-aperture sustained-outburst floor guard so the quiescent pre-eruption flux stays anchored as the baseline.

---

## 3. How We Reject False Positives

- **Stamp integrity check:** Every supporting epoch stamp is inspected for dipole structure, edge truncation, and negative-ring artifacts; bad stamps veto the cluster.
- **Saturated-core and diffraction-spike masking:** Residuals near saturated stars are rejected automatically.
- **Historical digest verification:** Forced-photometry backfill verifies the SHA-256 hash of every historical ASDF input before measuring pre-explosion flux.
- **External catalog check:** Candidates are cross-matched against the Transient Name Server (TNS), Gaia DR3, and AAVSO VSX to identify known novae or variables.

---

## 4. Confidence Tiers & Current Limits

- **`HIGH`:** Requires `≥ 5` clean stationary new-source detections with verified `isNewSource = true` and clean `9×9` stamps, or a vetted sustained outburst with `≥ 16` clean epochs.
- **`MEDIUM`:** Genuine `3–4` epoch stationary new-source detection (such as our `gbtds_f3_wfi16` candidate) or a cross-visit candidate awaiting deeper multi-filter confirmation.
- **`LOW`:** Sparse coverage or single-visit marginal signal.

---

## 5. Peer-Reviewed References

1. **Roman supernova survey design:** Hounsell, R., Scolnic, D., Foley, R. J., et al. (2018), *Simulations of the WFIRST Supernova Survey and Forecasts of Cosmological Constraints*, *The Astrophysical Journal*, 867, 23 — [DOI:10.3847/1538-4357/aac08b](https://doi.org/10.3847/1538-4357/aac08b).
2. **Proper image subtraction for transient discovery:** Zackay, B., Ofek, E. O., & Gal-Yam, A. (2016), *Proper Image Subtraction—Optimal Transient Detection, Photometry, and Hypothesis Testing*, *ApJ*, 830, 27 — [DOI:10.3847/0004-637X/830/1/27](https://doi.org/10.3847/0004-637X/830/1/27).
3. **Optimal image subtraction (DIA):** Alard, C., & Lupton, R. H. (1998), *A Method for Optimal Image Subtraction*, *ApJ*, 503, 325 — [DOI:10.1086/305984](https://doi.org/10.1086/305984).
