# Stellar Flares (`stellar_flare`)

> **Code modules:** [`src/planet.rs`](../../src/planet.rs) · [`src/timeseries.rs`](../../src/timeseries.rs) · [`src/confidence.rs`](../../src/confidence.rs) · [`tests/confidence_tests.rs`](../../tests/confidence_tests.rs)

---

## 1. Observer Overview

A stellar flare is a rapid magnetic eruption on a star, especially common on cool red dwarfs. In a light curve, a flare jumps upward quickly and then fades back down more slowly.

Because short upward spikes can also come from detector glitches or cosmic rays, every candidate flare must pass multi-point profile fitting and detector-wide systematic checks before reaching `HIGH` confidence.

---

## 2. Technical Detection Pipeline (`src/planet.rs`, `src/timeseries.rs`)

1. **Quiescent baseline:** `estimate_robust_baseline_flux()` anchors the quiet flux using the clock-time Voronoi visit-weighted baseline on DQ-clean exposures (`timeseries.rs:5042`).
2. **Two-sided exponential FRED fit (`planet.rs:2041–2105`):** Positive excursions (initial peak and fitted amplitude `≥ 3%`) are fit with a Fast-Rise, Exponential-Decay (FRED) profile:
   $$F(t) = B + A \begin{cases} e^{(t - t_p)/\tau_r}, & t < t_p \\ e^{-(t - t_p)/\tau_d}, & t \ge t_p \end{cases}$$
   with rise time constrained to $\tau_r \le 0.45\,\tau_d$.
3. **Model competition & sampling requirements (`planet.rs:2187–2307`):**
   - Standalone FRED fitting runs when no accepted microlensing fit is already present (`planet.rs:338`, so lens-vs-flare competition is asymmetric).
   - Accepted FRED fits require **`≥ 2` event points** (single-point spikes do not pass normal FRED acceptance), noise-adjusted $\Delta\chi^2 \ge 25$, leave-one-out SNR `≥ 4`, and dominance over step, quadratic drift, sinusoidal, two-harmonic, and sawtooth models.
4. **Ambiguity routing (`timeseries.rs:4587–4600`):** Incomplete-baseline brightening candidates can still route into `stellar_flare` at `MEDIUM` confidence without a retained FRED fit.

---

## 3. Emitted Vetting Codes & Current Limitations (`src/timeseries.rs`, `src/confidence.rs`)

- **`EPOCH_SYSTEMATIC` (reason `CHIP_SYSTEMATIC`):** Flags epochs where `≥ 5%` of detector reference stars spike upward (with `≥ 2×` as many spikes as dips) or `≥ 15%` brighten `≥ 2%` with `< 5%` dips. The veto applies to a target when enough event epochs overlap flagged frames **and** either the event amplitude is `≤ 0.15 mag` or the peak excursion is `≤ 2.5×` the chip systematic amplitude.
- **`COMPARISON_CORRELATED` (`det-v10`):** Symmetric DQ-clean positive comparison-star veto covering two regimes: (1) quiet comparison stars (`comparison_stars`) brightening concurrently (`c_amp ≥ 50%` of target amplitude and `≥ 1.2%`, or `≥ 2` co-brightening epochs with `≥ 55%` of target rise on DQ-clean epochs), and (2) local pairwise brightening packets within `250 px` sharing `≥ 2` clean peak epochs (`≥ 50%` overlap) with Pearson `r ≥ 0.65` (`≥ 6` shared clean epochs). DQ-invalid epochs are strictly skipped.
- **`PSF_MISMATCH` (reason `PSF_CONTRADICTED`):** When sufficient PSF samples exist, brightening events whose PSF amplitude falls below `30%` of the primary aperture amplitude are vetoed.
- **Moving-object crossing veto:** Brightening-dominated events are rejected when a linked `RCTD1` moving object crosses within `3.5 px` at the peak epoch.
- **Explicit per-channel evidence & multi-channel check (`confidence.rs`):** Packets record explicit `psfEvidence` / `diaEvidence` (`CONFIRMED`, `CONTRADICTED`, `UNAVAILABLE`, `INSUFFICIENT_SAMPLES`), and confidence promotion uses `multi_channel_ok = !psf_available || psf_confirmed || dia_confirmed`.

---

## 4. Authoritative Confidence Policy (`src/confidence.rs:376–414`)

- **`HIGH`:** Requires `≥ 16` clean epochs, no hard veto, `multi_channel_ok`, an accepted FRED fit, $\Delta\chi^2 \ge 50$, leave-one-out SNR `≥ 4`, and no ambiguity flag.
- **`MEDIUM`:** Passes vetoes with `≥ 16` clean epochs, but carries an ambiguity cap (such as `INCOMPLETE_BASELINE` or `MODERATE_SIGNAL_SNR`).
- **`LOW`:** `6–15` clean epochs (`SPARSE_COVERAGE`).

---

## 5. Literature References

1. **Empirical flare morphology (FRED):** Davenport, J. R. A., Hawley, S. L., et al. (2014), *Kepler Flares. II. The Temporal Morphology of White-Light Flares on GJ 1243*, *ApJ*, 797, 122 — [DOI:10.1088/0004-637X/797/2/122](https://doi.org/10.1088/0004-637X/797/2/122).
2. **Space-telescope flare catalog & vetting:** Davenport, J. R. A. (2016), *The Kepler Catalog of Stellar Flares*, *ApJ*, 829, 23 — [DOI:10.3847/0004-637X/829/1/23](https://doi.org/10.3847/0004-637X/829/1/23).
3. **Crowded-field PSF photometry:** Stetson, P. B. (1987), *DAOPHOT: A computer program for crowded-field stellar photometry*, *PASP*, 99, 191 — [DOI:10.1086/131977](https://doi.org/10.1086/131977).
