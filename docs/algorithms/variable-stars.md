# Pulsating & Rotating Variable Stars (`pulsating_rotating_variable`)

> **Code modules:** [`src/planet.rs`](../../src/planet.rs) · [`src/timeseries.rs`](../../src/timeseries.rs) · [`src/confidence.rs`](../../src/confidence.rs) · [`src/lookup.rs`](../../src/lookup.rs)

---

## 1. Observer Overview

Many stars vary smoothly without eclipses — pulsating stars (such as RR Lyrae, δ Scuti, and Cepheids) expand and contract, while spotted stars change brightness as they rotate.

In our short **5.0–5.4 hour** Bulge and **21.2 hour** LMC commissioning sequences, this group collects **periodic and smoothly varying stellar candidates**. The pipeline does not run a dedicated pulsation-vs-rotation subtype classifier yet.

---

## 2. Technical Detection Pipeline (`src/planet.rs`, `src/timeseries.rs`)

1. **Visit-weighted continuum:** `estimate_robust_baseline_flux()` centers the light curve on DQ-clean exposures (`timeseries.rs:5042`).
2. **Adaptive floating-mean weighted sinusoidal fit & alias diagnostics (`src/planet.rs`):**
   - Evaluates a Lomb–Scargle-style floating-mean model $F(t) = a + b\cos(2\pi f t) + c\sin(2\pi f t)$ across a `65`-point coarse frequency grid followed by two-stage adaptive local frequency refinement (`41` + `17` zoomed points around the winning peak; requiring `≥ 10` valid measurements and a `0.2%` uncertainty floor).
   - Estimates local curvature period uncertainty (`periodUncertaintyHr`, omitted when the best frequency sits on a search boundary and formatted to 4 significant digits) and normalized spectral window alias power $W(f) = \left|\sum w_i e^{-2\pi i f t_i}\right|^2 / \left(\sum w_i\right)^2 \in [0, 1]$ (`windowAliasPower`, Deeming 1975 / VanderPlas 2018) at the winning frequency so cadence aliases are flagged transparently.
   - Accepts a periodic fit when noise-adjusted $\Delta\chi^2 \ge 25$ over a constant baseline, relative semi-amplitude is `≥ 0.004`, at least `0.7` cycles are covered, and the fit separates cleanly from a permanent step jump.
3. **Smoothness fallback (`timeseries.rs:5821–5832`):**
   - Stars without an accepted periodic fit can still enter `pulsating_rotating_variable` (typically at `MEDIUM`) when they exhibit smooth temporal correlation via the von Neumann ratio ($\eta < 1.1$) and reduced $\chi^2 \ge 2.5$.
4. **Catalog associations:** Persistent positional matches to Gaia DR3 and AAVSO VSX are stored in `inventory/discovery_catalog_ids.json` (`496` persistent archive-wide associations, `0.035″` median separation on that matched subset; `72` Gaia DR3 and `2` AAVSO VSX among current `det-v10` variable discoveries). Live per-run catalog queries are often skipped (`UNVERIFIED_CATALOG_SKIPPED`), so absence of a catalog name does not prove novelty.

---

## 3. Emitted Vetting Codes (`src/timeseries.rs`, `src/confidence.rs`)

- **`EPOCH_SYSTEMATIC` (reason `CHIP_SYSTEMATIC`):** Vetoed synchronized detector jumps/drops cannot promote to `HIGH`.
- **`APERTURE_BLEND` & `PSF_MISMATCH` (`PSF_CONTRADICTED`):** Reject blended-neighbor or aperture-only dips; multi-channel confirmation uses `!psf_available || psf_confirmed || dia_confirmed`.
- **`COMPARISON_CORRELATED`:** Screens dip-dominated trends correlated with DQ-clean quiet comparison stars.

---

## 4. Authoritative Confidence Policy (`src/confidence.rs:474–499`)

- **`HIGH`:** Requires `≥ 16` clean epochs, no hard vetoes, `multi_channel_ok`, an accepted sinusoidal periodic fit covering **`≥ 1.5` phase cycles**, and $\Delta\chi^2 \ge 50$.
- **`MEDIUM`:** Passes vetoes with `≥ 16` clean epochs, but lacks `≥ 1.5` cycles or $\Delta\chi^2 \ge 50$ (flagged `INCOMPLETE_PERIOD` as the general fallback reason when `HIGH` periodic criteria fail, including smooth von Neumann trends).
- **`LOW`:** `6–15` clean epochs (`SPARSE_COVERAGE`).

---

## 5. Literature References

1. **Uneven-cadence periodograms:** VanderPlas, J. T. (2018), *Understanding the Lomb–Scargle Periodogram*, *ApJS*, 236, 16 — [DOI:10.3847/1538-4365/aab766](https://doi.org/10.3847/1538-4365/aab766).
2. **Gaia DR3 variability survey:** Gaia Collaboration, Vallenari, A., et al. (2023), *Gaia Data Release 3: Summary of the content and survey properties*, *A&A*, 674, A1 — [DOI:10.1051/0004-6361/202243940](https://doi.org/10.1051/0004-6361/202243940).
3. **Crowded-field photometry:** Stetson, P. B. (1987), *DAOPHOT: A computer program for crowded-field stellar photometry*, *PASP*, 99, 191 — [DOI:10.1086/131977](https://doi.org/10.1086/131977).
