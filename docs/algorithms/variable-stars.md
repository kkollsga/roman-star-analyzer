# Pulsating & Rotating Variable Stars (`pulsating_rotating_variable`)

> **Code modules:** [`src/timeseries.rs`](../../src/timeseries.rs) · [`src/lookup.rs`](../../src/lookup.rs)

---

## 1. Plain-Language Overview

Many stars change brightness smoothly and rhythmically without another star eclipsing them:

- **Pulsating variables** (such as RR Lyrae, δ Scuti, and Cepheid stars) physically expand and contract, pulsing over hours to days.
- **Rotating spotted variables** carry dark starspots across their visible face as they spin, creating smooth wave-like light curves.

---

## 2. How the Algorithm Detects Variable Stars

1. **Visit-weighted continuum normalization:** The clock-time Voronoi baseline (`estimate_robust_baseline_flux()`) centers each star's light curve without letting dense early visits bias the mean level.
2. **Uneven-cadence sinusoidal & periodogram modeling:** Because Roman visits are spaced unevenly in time, the detector fits sinusoidal models across trial frequencies (generalized Lomb–Scargle style least-squares harmonic fitting) and compares the reduced $\chi^2$ improvement against flat-line, box-dip, and flare templates.
3. **Smoothness & duty-cycle separation:** Continuous waves spanning both positive and negative excursions around the baseline separate smoothly varying stars from localized dips (`eclipsing_binary` / `planet_or_lens`) and one-sided spikes (`stellar_flare`).
4. **Known-variable cross-matching:** Every target is astrometrically matched (median accuracy `0.035″`) against **AAVSO VSX** and **ESA Gaia DR3**. Previously cataloged variables retain their official designation and `known_system_redetected` tier even when they also exhibit flares or outbursts.

---

## 3. How We Reject False Positives

- **Ensemble comparison-star check (`COMPARISON_CORRELATED`):** Slow instrumental drift across a 5-day window can mimic a long-period wave. Comparing the target against DQ-clean steady neighbors removes shared zero-point trends.
- **Multi-aperture stability (`APERTURE_BLEND`):** Genuine intrinsic stellar pulsation maintains a stable fractional amplitude across `r15`, `r25`, and 2D PSF photometry, whereas seeing/focus drift or nearby bright variables produce aperture-dependent amplitude changes.
- **Epoch-systematic screening (`EPOCH_SYSTEMATIC`):** Synchronized chip-wide shifts are vetoed before confidence assignment.

---

## 4. Confidence Tiers & Current Limits

- **`HIGH`:** Requires `≥ 16` DQ-clean epochs, high signal-to-noise continuous variability confirmed across photometry channels, and zero vetting flags.
- **`MEDIUM`:** Real smooth variability whose apparent period is longer than the ~5-day preview baseline (incomplete phase cycle) or whose amplitude approaches crowded-field scatter limits.
- **`LOW`:** Sparse coverage (`< 16` clean epochs).

---

## 5. Peer-Reviewed References

1. **Uneven-cadence periodograms:** VanderPlas, J. T. (2018), *Understanding the Lomb–Scargle Periodogram*, *ApJS*, 236, 16 — [DOI:10.3847/1538-4365/aab766](https://doi.org/10.3847/1538-4365/aab766).
2. **Gaia DR3 variable star sky:** Gaia Collaboration, Vallenari, A., et al. (2023), *Gaia Data Release 3: Summary of the content and survey properties*, *A&A*, 674, A1 — [DOI:10.1051/0004-6361/202243940](https://doi.org/10.1051/0004-6361/202243940).
3. **Crowded-field photometry:** Stetson, P. B. (1987), *DAOPHOT: A computer program for crowded-field stellar photometry*, *PASP*, 99, 191 — [DOI:10.1086/131977](https://doi.org/10.1086/131977).
