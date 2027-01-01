# Planets & Microlensing (`planet_or_lens`)

> **Code modules:** [`src/planet.rs`](../../src/planet.rs) · [`src/confidence.rs`](../../src/confidence.rs) · [`src/timeseries.rs`](../../src/timeseries.rs) · [`tests/planet_tests.rs`](../../tests/planet_tests.rs) · [`tests/confidence_tests.rs`](../../tests/confidence_tests.rs)

---

## 1. Observer Overview

Roman looks for distant worlds using two different light patterns:

- **Transit-like dips:** A planet passes across the face of its star, blocking a small fraction of starlight for a few hours.
- **Microlensing brightenings:** A foreground star or rogue planet drifts near the line of sight to a distant background star, bending and magnifying the background starlight into a smooth, symmetric rise and fall.

Because our current Roman commissioning sequences span only **5.0–5.4 hours** (Galactic Bulge) and **21.2 hours** (LMC), short observed events are **transit-like or lens-like candidates**, not confirmed exoplanets.

---

## 2. Technical Detection Pipeline (`src/planet.rs`)

### Channel A — Weighted Box Least Squares (BLS)
1. **Baseline:** `estimate_robust_baseline_flux()` computes a Voronoi clock-time visit-weighted baseline on DQ-clean exposures (`src/timeseries.rs:5042`).
2. **Two-level weighted box statistic:** For each trial box, the code computes the inverse-variance weighted flux drop significance:
   $$S = \frac{\bar{F}_{\mathrm{out}} - \bar{F}_{\mathrm{in}}}{\sqrt{1/W_{\mathrm{in}} + 1/W_{\mathrm{out}}}}$$
   (corresponding to $\Delta\chi^2 = S^2$ for white Gaussian noise), then divides $S$ by an empirical red-noise factor (`planet.rs:707, 952`).
3. **Single-event vs periodic mode (`planet.rs:682–844`):**
   - Periodic BLS requires **`≥ 6 hours`** of span, searches `128` phase bins and `7` fractional widths across a nonuniform frequency grid, and requires `≥ 3` in-box measurements and `≥ 2` sampled cycles.
   - Because all 108 current Galactic Bulge commissioning sectors span `5.01–5.37 hours` (`< 6 h`), Bulge BLS runs through the **single-event pathway**.
4. **Planetary vs EB separation (`planet.rs:1030–1083`):** The code does not run a physical limb-darkened ingress/egress shape classifier. Instead, it separates the EB regime using estimated companion radius `> 22 R_Earth` (assuming a `1 R_Sun` host star at `timeseries.rs:3801`), secondary-eclipse evidence (`SNR ≥ 4`), and odd/even depth mismatch.
5. **2-point cadence edge case:** Non-EB 2-point transit fits can still be retained at **`MEDIUM`** under `CADENCE_LIMITED_2PT` (`timeseries.rs:4547`), whereas `HIGH` requires `≥ 3` valid in-transit points.

### Channel B — Gravitational Microlensing (PSPL & Uniform-Disk FSPL)
1. **Point-source point-lens (PSPL):** Fits $u(t) = \sqrt{u_0^2 + ((t - t_0)/t_E)^2}$ and $A(u) = (u^2 + 2) / (u\sqrt{u^2 + 4})$ with source flux and optional blend flux (`planet.rs:1474`).
2. **Finite-source point-lens (FSPL):** Evaluates uniform-disk magnification via numerical quadrature precomputed on a `241 × 97` interpolation table, switching to PSPL for $u / \rho \ge 6$ (`planet.rs:2480–2629`).
3. **Competing-model checks:** Symmetry is enforced implicitly by the PSPL/FSPL profile and by comparing $\Delta\chi^2$ margins against FRED flares, drift, and harmonic models (`confidence.rs:279–315`).
4. **Caustic heuristic:** `BINARY_CAUSTIC` flags localized residual runs (`planet.rs:1875`) as a heuristic precursor, not a full binary-lens light-curve fit.

---

## 3. Emitted Vetting Codes & Quality Controls (`src/timeseries.rs`, `src/confidence.rs`)

- **`EPOCH_SYSTEMATIC` (reason `CHIP_SYSTEMATIC`):** Flags epochs where `≥ 3.5%` of `≥ 50` clean detector reference stars show qualifying dips (or `≥ 12%` drop `≥ 2%`).
- **`COMPARISON_CORRELATED`:** Checks up to 4 quiet neighbor stars (reduced $\chi^2 < 2.2$, $|\Delta m| \le 0.8$, separation `≥ 20 px`) on DQ-clean epochs for correlated dips **and** correlated brightenings (`det-v10`), plus local pairwise brightening packets within `250 px` (`r ≥ 0.65`, `≥ 2` shared peak epochs).
- **`APERTURE_BLEND`:** Rejects dips where `r15` depth `< 45%` of primary depth, or `r35` depth `> 2.2×` `r15` with `r15 < 50%` of primary.
- **`PSF_MISMATCH` (reason `PSF_CONTRADICTED`):** Rejects dips `≥ 0.8%` whose measured PSF depth is `< 35%` of primary depth (and brightenings `≥ 1.5%` whose PSF amplitude is `< 30%` of primary).
- **Explicit channel evidence & empirical error floor (`det-v10`):** Proof packets emit explicit `psfEvidence` / `diaEvidence` (`CONFIRMED`, `CONTRADICTED`, `UNAVAILABLE`, `INSUFFICIENT_SAMPLES`) alongside `multi_channel_ok = !psf_available || psf_confirmed || dia_confirmed`. Sectors with `≥ 15` quiet stars per 1-mag bin also apply an empirical quiet-star excess-scatter floor before significance scoring.
- **Component-level synthetic benchmark (`benchmark-recovery --trials 30 --seed 2026`):** On synthetic 120-epoch / 20-hour white-noise curves (`0.35%` transit, `0.15%` noise) plus specific FSPL, flare, step, and AR(1) red-noise tests (`src/planet.rs`), the release binary reproduces **`83.33%`** shallow-transit recovery, **`100%`** FSPL recovery, and **`0/0/0`** false positives in 30 negative trials per nuisance class (~9.5% one-sided 95% upper bound; component-level only).
- **Real-cadence archive benchmark (`benchmark-archive --trials 30 --seed 2026`, `src/timeseries.rs`):** Strictly read-only, single-star injection-recovery directly onto real quiet Roman `RCE3` light curves (using actual commissioning noise, empirical noise bins, visit cadence, DQ masks, real PSF/DIA/multi-aperture/centroid vetting, and subtype-specific recovery criteria; chip-wide `EPOCH_SYSTEMATIC` and neighbor `COMPARISON_CORRELATED` vetoes are outside this single-star scope):
  - **Galactic Bulge (`gbtds_f1_wfi01/rokyholler`, 35 ep, `5.37 h`, `4,106` quiet stars):** `2.5%` transit **`0.0%`** (demonstrating that pre-focus Bulge commissioning scatter and 5.4 h cadence prevent 2.5% transit recovery), FSPL microlensing **`73.33%`** (`HIGH`), `15%` FRED flare **`86.67%`** (`HIGH`), `35%` EB **`96.67%`** (`HIGH`), untouched quiet null **`0.0%`** (`0/30`), sign-inverted quiet null **`10.0%`** (`0 HIGH`, `3/30 MEDIUM`).
  - **LMC (`lmc_1018_wfi01/rokyholler`, 35 ep, `21.21 h`, `6,726` quiet stars):** `2.5%` transit **`40.0%`** (`12/30 MEDIUM`), FSPL microlensing **`96.67%`** (`HIGH`), `15%` FRED flare **`90.0%`** (`HIGH`), `35%` EB **`96.67%`** (`HIGH`), untouched quiet null **`0.0%`** (`0/30`), sign-inverted quiet null **`3.33%`** (`0 HIGH`, `1/30 MEDIUM`).

---

## 4. Authoritative Confidence Policy (`src/confidence.rs:279–359`)

- **`HIGH` (Transit):** `≥ 16` clean epochs, no hard veto, `multi_channel_ok`, `≥ 3` valid in-transit points, BLS SNR `≥ 8`, odd/even ratio `0.80–1.25` when measurable, secondary SNR `< 4`, and no ambiguity flag. *(Periodic repetition is not strictly required by `confidence.rs`.)*
- **`HIGH` (Microlensing):** `≥ 16` clean epochs, no hard veto, `multi_channel_ok`, $\Delta\chi^2 \ge 50$, outside reduced $\chi^2 \le 3$, leave-two-out SNR `≥ 4.5`, and available flare/drift/harmonic $\Delta\chi^2$ margins `≥ 10`.
- **`MEDIUM`:** Passes vetoes with `≥ 16` clean epochs, but carries an ambiguity cap (`CADENCE_LIMITED_2PT`, `LENS_VS_HARMONIC`, etc.). In the current `det-v10` 126-sector commissioning inventory, all `6` `planet_or_lens` entries sit in `MEDIUM` (`4` transit candidates and `2` ambiguity-routed brightening candidates whose underlying tier is `unexplained_signal`).
- **`LOW`:** `6–15` clean epochs (`SPARSE_COVERAGE`).

---

## 5. Literature References

1. **Weighted Box Least Squares (BLS):** Kovács, G., Zucker, S., & Mazeh, T. (2002), *A box-fitting algorithm in the search for periodic transits*, *A&A*, 391, 369–377 — [DOI:10.1051/0004-6361:20020802](https://doi.org/10.1051/0004-6361:20020802).
2. **Point-source microlensing (PSPL):** Paczyński, B. (1986), *Gravitational microlensing by the galactic halo*, *ApJ*, 304, 1–5 — [DOI:10.1086/164140](https://doi.org/10.1086/164140).
3. **Finite-source microlensing (FSPL):** Witt, H. J., & Mao, S. (1994), *Can lensed stars be regarded as pointlike for microlensing by MACHOs?*, *ApJ*, 430, 505–510 — [DOI:10.1086/174426](https://doi.org/10.1086/174426).
4. **Roman Galactic Bulge exoplanet yield:** Penny, M. T., Gaudi, B. S., Kerins, E., et al. (2019), *Predictions of the WFIRST Microlensing Survey. I. Bound Planet Detection Rates*, *ApJS*, 241, 3 — [DOI:10.3847/1538-4365/aafb69](https://doi.org/10.3847/1538-4365/aafb69).
5. **Correlated red noise in transit detection:** Pont, F., Zucker, S., & Queloz, D. (2006), *The effect of red noise on planetary transit detection*, *MNRAS*, 373, 231–242 — [DOI:10.1111/j.1365-2966.2006.11012.x](https://doi.org/10.1111/j.1365-2966.2006.11012.x).
6. **Kepler background blend & automated vetting:** Bryson, S. T., et al. (2013), *Identification of Background False Positives from Kepler Data*, *PASP*, 125, 889–923 — [DOI:10.1086/671767](https://doi.org/10.1086/671767); Coughlin, J. L., et al. (2016), *Planetary Candidates Observed by Kepler. VII.*, *ApJS*, 224, 12 — [DOI:10.3847/0067-0049/224/1/12](https://doi.org/10.3847/0067-0049/224/1/12).
