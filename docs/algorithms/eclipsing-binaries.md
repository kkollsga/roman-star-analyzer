# Eclipsing Binaries (`eclipsing_binary`)

> **Code modules:** [`src/timeseries.rs`](../../src/timeseries.rs) · [`src/lookup.rs`](../../src/lookup.rs) · [`src/confidence.rs`](../../src/confidence.rs) · [`tests/confidence_tests.rs`](../../tests/confidence_tests.rs)

---

## 1. Observer Overview

An eclipsing binary is a pair of stars orbiting nearly edge-on to Earth. When one star passes in front of its partner, the combined light drops sharply (often by `10%` to `65%`) and recovers as the eclipse ends.

In Roman's current **5.0–5.4 hour** Bulge and **21.2 hour** LMC commissioning sequences, eclipsing-binary candidates are the largest single population. Many binaries have orbital periods longer than 5 hours, so we separate eclipses that show recovery on both flanks from partial one-sided drops at the edge of the observing window.

---

## 2. Technical Detection Pipeline (`det-v9`, `src/timeseries.rs`)

Roman's Bulge commissioning sequence packs 5 exposures per visit early (V1–V5) and 2 exposures per visit late (V6–V10). An unweighted median locks onto the denser early visits and distorts baselines. `estimate_robust_baseline_flux()` (`timeseries.rs:5042–5368`, shared by `reanalyze_archive`, `lookup_object`, and `compute_star_curve_stats_with_hours`) addresses this in three steps:

1. **Clock-time Voronoi visit-weighted baseline (`timeseries.rs:5042–5159`):**
   - Splits exposures into visits whenever consecutive timestamps are separated by `> 0.15 hours` (`VISIT_GAP_HOURS`).
   - Computes clean positive visit medians. When `≥ 4` usable visits exist, assigns centered trapezoidal clock-time weights internally and half-neighbor weights at the boundary visits (falling back to a standard clean median otherwise).
2. **Time-reversal-symmetric wide-eclipse continuum guard (`timeseries.rs:5220–5328`):**
   - Triggers when raw amplitude is `≥ 0.65 mag`, initial weighted baseline sits `< 85%` of maximum flux, bright plateau samples (`≥ 88%` of maximum) span `≥ 2` visits (or `≥ 4` samples in the short-visit fallback), and the minimum lies strictly inside the window with `≥ 15%` flux-range recovery on *both* sides.
   - Anchors the continuum to the bright out-of-eclipse plateau. This guard is invariant under time reversal and does not trigger on monotonic outbursts.
3. **Geometric EB modeling, classification & shoulder-recovery check (`src/planet.rs`, `src/timeseries.rs`):**
   - On deep dips (`≥ 6%` drop, `≥ 8` valid points), `fit_geometric_eb_model()` fits a lightweight Gaia DR3-style (Mowlavi et al. 2023) geometric model combining a primary inverted Gaussian with a jointly optimized out-of-eclipse ellipsoidal cosine (`0.25–2.5×` span log-spaced grid + local refinement) and nested-model comparison against a distinct secondary inverted Gaussian eclipse (`≥ 2` genuinely dipped points inside `1.5 σ₂`, beating both primary-only and ellipsoidal models by `Δχ² ≥ 16`), rejecting permanent 2-level step discontinuities (`fit_step_jump_chi2`) and outputting `detached_primary`, `detached_double`, or `ellipsoidal_binary` (requiring red-noise-adjusted $\Delta\chi^2 \ge 25$).
   - Deep dips confirmed by BLS (`> 22 R_Earth` / secondary / odd-even criteria), blended-binary criteria, or dominant `≥ 6σ` dips classify as `eclipsing_binary`.
   - Unless periodic BLS already succeeds with `SNR ≥ 8`, `is_partial_edge_eclipse()` tests whether both shoulders recover by at least `25%` of the larger shoulder depth and `≥ 3σ`. One-sided edge drops receive **`PARTIAL_ECLIPSE_EDGE`** (a project-specific shoulder-recovery rule inspired by Kepler, TESS, and Gaia EB catalog practices).

---

## 3. Emitted Vetting Codes & Visual Stamp Notes (`src/timeseries.rs`)

- **`PSF_MISMATCH` (reason `PSF_CONTRADICTED`, `timeseries.rs:4333–4355`):** Evaluated *before* `BLENDED_BINARY` promotion so an aperture-only `r15` dip contradicted by flat PSF (`< 35%` of primary depth) and flat DIA cannot bypass vetting.
- **`APERTURE_BLEND` (`timeseries.rs:4360`):** Flags dips where `r15 < 45%` of primary depth or `r35 > 2.2× r15` with `r15 < 50%` of primary on DQ-clean epochs.
- **`EPOCH_SYSTEMATIC` & `COMPARISON_CORRELATED`:** Reject synchronized detector drops and neighbor-correlated dips.
- **`SINGLE_EPOCH_OUTLIER`:** Rejects single-exposure dropouts (`< 2` genuinely dipped DQ-clean epochs, or leave-one-out reduced $\chi^2 < 1.8$ with second-largest $|z| < 3.0$) so unmasked cosmic rays or single-frame glitches in `DATA + DUMO` extraction cannot promote as eclipsing binaries.
- **Postage stamps:** Retained `15×15` cutouts (`candidate_stamps.json`, radially tapered from `3.6` to `5.0 px` and rounded to 2 decimals) aid visual inspection when present; individual frames or entries may be absent in older shards.

---

## 4. Authoritative Confidence Policy (`src/confidence.rs:445–472`)

- **`HIGH`:** Requires `≥ 16` clean epochs, no hard vetoes, `multi_channel_ok`, **at least one** of `{periodic BLS SNR ≥ 8, amplitude ≥ 0.12 mag, or BLENDED_BINARY}`, and no active ambiguity cap (so `PARTIAL_ECLIPSE_EDGE` caps non-periodic edge drops at `MEDIUM`).
- **`MEDIUM`:** Passes vetoes with `≥ 16` clean epochs, but carries `PARTIAL_ECLIPSE_EDGE` or another ambiguity cap.
- **`LOW`:** `6–15` clean epochs (`SPARSE_COVERAGE`).

---

## 5. Literature Precedents

1. **Kepler Eclipsing Binary Catalog:** Kirk, B., Conroy, K., Prša, A., et al. (2016), *Kepler Eclipsing Binary Stars. VII.*, *AJ*, 151, 68 — [DOI:10.3847/0004-6256/151/3/68](https://doi.org/10.3847/0004-6256/151/3/68).
2. **TESS Eclipsing Binary Catalog:** Prša, A., Kochoska, A., Conroy, K. E., et al. (2022), *TESS Eclipsing Binary Stars. I.*, *ApJS*, 258, 16 — [DOI:10.3847/1538-4365/ac324a](https://doi.org/10.3847/1538-4365/ac324a).
3. **Gaia DR3 Eclipsing Binary Catalog:** Mowlavi, N., Holl, B., Lecoeur-Taïbi, I., et al. (2023), *Gaia Data Release 3: The first Gaia catalogue of eclipsing binary candidates*, *A&A*, 674, A16 — [DOI:10.1051/0004-6361/202245330](https://doi.org/10.1051/0004-6361/202245330).
4. **Background blend vetting:** Bryson, S. T., et al. (2013), *Identification of Background False Positives from Kepler Data*, *PASP*, 125, 889–923 — [DOI:10.1086/671767](https://doi.org/10.1086/671767).
